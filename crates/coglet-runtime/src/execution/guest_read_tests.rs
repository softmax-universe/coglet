use super::*;
use crate::{NativeEngine, NativeSchedule, SurfaceBinding, SurfaceSession};
use std::sync::{Arc, Mutex};

const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OP: &str = "fixture.observe";
const URI: &str = "https://fixture.invalid/observe";

#[path = "../guest_camera_read_return_tests.rs"]
mod camera_return;
#[path = "../guest_read_return_tests.rs"]
mod originating_return;

#[test]
fn guest_read_native_limits_are_fixed_for_authenticated_replay() {
    let (setup, wasm, _) = fixture(false);
    let budgets = &setup["manifest"]["budgets"];
    for (runtime, stack) in [
        (16_777_216, 65_536),
        (8_388_608, 131_072),
        (8_388_608, 32_768),
    ] {
        assert!(NativeEngine::with_profile(wasm.clone(), budgets, runtime, stack, true).is_err());
    }
    NativeEngine::with_profile(wasm, budgets, 8_388_608, 65_536, true).unwrap();
}

fn fixture(abort: bool) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    fixture_for_surface(abort, SURFACE)
}

fn fixture_for_surface(
    abort: bool,
    requested_surface: &str,
) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    build_fixture(abort, requested_surface, false)
}

fn build_fixture(
    abort: bool,
    requested_surface: &str,
    observe_reply: bool,
) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    build_fixture_with_query(abort, requested_surface, observe_reply, false)
}

fn build_fixture_with_query(
    abort: bool,
    requested_surface: &str,
    observe_reply: bool,
    query: bool,
) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    let mut catalog = json!({
        "version":1, "namespace":"fixture",
        "rules":{"empty":{"op":"record","fields":[]}},
        "schemas":{URI:"empty"},
        "entries":{"fixture.sensor":["fixture.sensor_owner"]},
        "operations":{OP:{"entry":"fixture.sensor","direction":"read","input":URI,
            "output":URI,"resources":["fixture.sensor_owner"],"single_owner":true}}
    });
    if query {
        catalog["rules"]["text"] = json!({"op":"primitive","name":"tstr"});
        catalog["rules"]["query"] = json!({"op":"record","fields":
            (["owner", "source_epoch", "item_id"].map(|name| json!({
                "name":name,"optional":false,"type":{"op":"ref","name":"text"}})))});
        catalog["rules"]["answer"] = json!({"op":"record","fields":
            (["owner", "source_epoch", "answer"].map(|name| json!({
                "name":name,"optional":false,"type":{"op":"ref","name":"text"}})))});
        catalog["schemas"][URI] = json!("answer");
        catalog["schemas"]["https://fixture.invalid/query"] = json!("query");
        catalog["operations"][OP]["input"] = json!("https://fixture.invalid/query");
    }
    let raw = serde_json::to_vec(&catalog).unwrap();
    let catalog = TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        &raw,
        &digest(&raw),
        crate::ContractProfile::Surface02,
    )
    .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let request = |id: char, correlation: char| {
        cbor(
            &json!({"id":id.to_string().repeat(32),"surface":requested_surface,"capability":OP,
            "deadline":500_000,"correlation_id":correlation.to_string().repeat(32),
            "args":if query { json!({"owner":"synthetic-owner", "source_epoch":"1".repeat(32),
                "item_id":"synthetic-item"}) } else { json!({}) }}),
        )
        .unwrap()
    };
    let raw = request('a', 'b');
    let witness = request('e', 'f');
    let inbox_id = guest_read::inbox_identity(&json!(OWNER), &"a".repeat(32)).unwrap();
    let expected = format!(
        "{}\n",
        json!({"id":inbox_id,"index":0,"sender":OWNER,"event":{
            "source":OWNER,"kind":guest_read::REPLY,"seq":1,"logical_time":0,
            "payload":{"id":"a".repeat(32),"ok":true,"snapshot":9,"value":{}},"correlation_id":"b".repeat(32)
        }})
    );
    let wat_bytes = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("\\{byte:02x}"))
            .collect::<String>()
    };
    let observer = if observe_reply {
        format!(
            r#"
        (data (i32.const 2048) "inbox.jsonl")
        (data (i32.const 3072) "{expected}")
        (data (i32.const 4096) "{witness}")
        (func $observe (local $index i32)
            ;; Read the host-owned inbox through WASI. An extra byte or a
            ;; mismatch anywhere in the line suppresses the witness read.
            i32.const 4 i32.const 0 i32.const 2048 i32.const 11 i32.const 0
            i64.const 2 i64.const 0 i32.const 0 i32.const 32 call $open
            if return end
            i32.const 40 i32.const 5120 i32.store
            i32.const 44 i32.const {n} i32.const 1 i32.add i32.store
            i32.const 32 i32.load i32.const 40 i32.const 1 i32.const 48 call $read_file
            if return end
            i32.const 48 i32.load i32.const {n} i32.ne
            if return end
            (loop $compare
                local.get $index i32.const 3072 i32.add i32.load8_u
                local.get $index i32.const 5120 i32.add i32.load8_u
                i32.ne if return end
                local.get $index i32.const 1 i32.add local.tee $index
                i32.const {n} i32.lt_u br_if $compare)
            i32.const 4096 i32.const {witness_len} call $read drop)
        "#,
            expected = wat_bytes(expected.as_bytes()),
            witness = wat_bytes(&witness),
            n = expected.len(),
            witness_len = witness.len(),
        )
    } else {
        "(func $observe)".to_owned()
    };
    let imports = if observe_reply {
        r#"(import "wasi_snapshot_preview1" "path_open"
                (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
           (import "wasi_snapshot_preview1" "fd_read"
                (func $read_file (param i32 i32 i32 i32) (result i32)))"#
    } else {
        ""
    };
    let handler = if observe_reply {
        format!(
            "local.get 2 i64.eqz if i32.const 1024 i32.const {} call $read drop else call $observe end",
            raw.len()
        )
    } else {
        format!("i32.const 1024 i32.const {} call $read drop", raw.len())
    };
    let wasm = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "read" (func $read (param i32 i32) (result i32)))
        {imports}
        (memory (export "memory") 1 2)
        (data (i32.const 1024) "{encoded}")
        {observer}
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            {handler} i32.const {status}))"#,
        encoded = wat_bytes(&raw),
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
    configured_service(
        RuntimeService::open_with_catalog(path, setup, 8, catalog).unwrap(),
        setup,
    )
}

fn configured_service(mut service: RuntimeService, setup: &Value) -> Arc<Mutex<RuntimeService>> {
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

fn authorized_records<'a>(service: &'a RuntimeService, setup: &Value) -> &'a [Value] {
    let trace = &setup["inputs"]["trace_id"];
    service
        .guest_read_records(trace, &|coglet, actual| {
            assert_eq!(coglet, OWNER);
            assert_eq!(actual, trace);
            Ok(())
        })
        .unwrap()
}

#[test]
fn guest_read_public_records_and_seal_require_private_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let service = service(&path, &setup, catalog.clone());
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();
    reply(&mut adapter, json!({}));

    let trace = &setup["inputs"]["trace_id"];
    let archive = {
        let mut locked = service.lock().unwrap();
        assert!(locked.records().is_empty());
        assert_eq!(authorized_records(&locked, &setup).len(), 1);
        let refuse = |coglet: &Value, actual: &Value| {
            assert_eq!(coglet, OWNER);
            assert_eq!(actual, trace);
            Err("refused".into())
        };
        assert_eq!(
            locked.guest_read_records(trace, &refuse).unwrap_err(),
            "refused"
        );

        assert_eq!(inbox(&locked)[0]["event"]["payload"]["ok"], true);
        for (path, offset) in [
            ("@step/0", 0),
            ("@step/999", 0),
            ("/data/inbox.jsonl", 0),
            ("/data/inbox.jsonl", u64::MAX),
        ] {
            assert_eq!(
                locked.receiver_read(path, offset, 65536).unwrap_err(),
                "permission_denied"
            );
        }
        let changes = locked
            .state
            .staged_boundary
            .as_ref()
            .unwrap()
            .changes
            .clone();
        assert_eq!(changes[0]["method"], guest_read::REPLY);
        let mut runtime =
            Runtime::reconstruct(&setup, authorized_records(&locked, &setup)).unwrap();
        assert!(runtime.records().is_empty());
        assert_eq!(
            runtime.seal_boundary(trace, 0, &changes).unwrap_err(),
            "guest read archive is private"
        );
        assert_eq!(
            locked.seal_boundary(trace, 0, &[]).unwrap_err(),
            "guest read archive is private"
        );
        assert_eq!(
            locked
                .seal_guest_read_boundary(trace, 0, &[], &refuse)
                .unwrap_err(),
            "refused"
        );

        let sealed = locked
            .seal_guest_read_boundary(trace, 0, &[], &|coglet, actual| {
                assert_eq!(coglet, OWNER);
                assert_eq!(actual, trace);
                Ok(())
            })
            .unwrap();
        assert_eq!(sealed["boundary"], json!(changes));
        assert_eq!(authorized_records(&locked, &setup)[1], sealed);
        assert!(locked.records().is_empty());
        locked
            .export_guest_read_archive(trace, &|_, _| Ok(()))
            .unwrap()
    };
    drop(adapter);
    drop(service);

    let reopened = RuntimeService::open_with_catalog(&path, &setup, 8, catalog).unwrap();
    assert!(reopened.records().is_empty());
    assert_eq!(authorized_records(&reopened, &setup).len(), 2);
    assert_eq!(
        reopened
            .export_guest_read_archive(trace, &|_, _| Ok(()))
            .unwrap(),
        archive
    );
    let hashes = Runtime::replay_guest_read_archive(
        &archive,
        &digest(&archive),
        crate::ContractProfile::Surface02,
    )
    .unwrap();
    assert_eq!(hashes.len(), 2);
}

#[test]
fn guest_read_replay_refuses_extra_materialized_wake_before_engine_entry() {
    let (mut setup, wasm, _) = fixture(false);
    let negative_id = "a".repeat(32);
    let positive_id = "e".repeat(32);
    let correlation = "b".repeat(32);
    let message = |index, id: &str, payload| {
        json!({
            "id":guest_read::inbox_identity(&json!(OWNER), id).unwrap(),
            "index":index,"sender":OWNER,"event":{
                "source":OWNER,"kind":guest_read::REPLY,"seq":index,"logical_time":0,
                "correlation_id":correlation,"payload":payload
            }
        })
    };
    let negative = message(
        0,
        &negative_id,
        json!({
            "id":negative_id,"ok":false,
            "error":{"code":"permission_denied","message":"Guest read unavailable","retryable":false}
        }),
    );
    let positive = message(
        1,
        &positive_id,
        json!({
            "id":positive_id,"ok":true,"snapshot":9,"value":{}
        }),
    );
    setup["initial_files"]["/data/inbox.jsonl"] =
        json!(hex::encode(format!("{negative}\n{positive}\n")));
    setup["initial_reads"] = json!({"ids":[negative_id,positive_id],"pending":{}});
    setup["initial_inbox_wakes"] = json!([0]);
    let mut inputs = setup["inputs"].clone();
    inputs["coglet"] = json!(OWNER);
    inputs["budgets"] = setup["manifest"]["budgets"].clone();
    inputs["events"] = json!([{
        "source":OWNER,"kind":"runtime.inbox","seq":2,"logical_time":0,
        "correlation_id":correlation,"payload":{"index":0,"id":negative["id"]}
    }]);
    inputs["grants"] = json!([]);
    inputs["read_context"] = json!({
        "profile":coglet_types::staged_read::PROFILE,
        "code_hash":digest(&wasm),
        "manifest_hash":digest(&cbor(&setup["manifest"]).unwrap()),
        "installed_revision":digest(b"unmanaged"),"sources":{}
    });
    let mut engine =
        NativeEngine::with_profile(wasm, &inputs["budgets"], 8_388_608, 65_536, true).unwrap();
    let mut control = Runtime::reconstruct(&setup, &[]).unwrap();
    let record = control.step(&inputs, &mut engine).unwrap()["journal"].clone();
    assert_eq!(record["status"], "committed");
    let records = [record];
    assert_eq!(
        Runtime::reconstruct(&setup, &[])
            .unwrap()
            .replay(&records, &mut engine)
            .unwrap()
            .len(),
        1
    );

    struct RefuseEntry;
    impl Engine for RefuseEntry {
        fn admit(&mut self, _: &Value, _: &StepHost) -> Result<()> {
            panic!("invalid wake ledger reached engine admission");
        }
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            panic!("invalid wake ledger reached guest execution");
        }
    }
    // Same inbox bytes, pins, tree hashes and record checksum. The only
    // changed input is the reconstructed ledger of still-undelivered wakes.
    setup["initial_inbox_wakes"] = json!([0, 1]);
    let mut runtime = Runtime::reconstruct(&setup, &[]).unwrap();
    assert_eq!(
        runtime.replay(&records, &mut RefuseEntry).unwrap_err(),
        "empty guest read authority requires exactly one pending inbox wake"
    );
}

#[cfg(feature = "device")]
#[test]
fn guest_read_manage_step_fails_without_reserving_a_wake() {
    let dir = tempfile::tempdir().unwrap();
    let (mut setup, _, catalog) = fixture(false);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut locked = service.lock().unwrap();
    locked
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    locked.managed_start().unwrap();
    let request = |method, id: &str| {
        json!({
            "method":method, "target":OWNER, "correlation_id":id,
            "timeout_ms":5000, "params":{}, "context":{"actor":format!("hub:{}", "1".repeat(64))}
        })
    };
    let pause = "1".repeat(32);
    locked
        .receiver_admit(&request("manage.pause", &pause))
        .unwrap();
    locked.receiver_apply(&pause, &|| Ok(())).unwrap();
    let step = "2".repeat(32);
    let request = request("manage.step", &step);
    assert_eq!(locked.receiver_admit(&request).unwrap()["state"], "queued");
    let seq = locked.state.runtime.next_source_seq;
    assert!(
        locked
            .receiver_prepare_native_step(&step, &json!([OP]), &|| Ok(()))
            .unwrap()
            .is_none()
    );
    let receipt = &locked.receiver_step_result(&step).unwrap()["receipt"];
    assert_eq!(receipt["state"], "failed");
    assert_eq!(receipt["error"]["code"], "unavailable");
    assert_eq!(locked.receiver_admit(&request).unwrap(), *receipt);
    assert_eq!(locked.receiver_pending_len(), 0);
    assert_eq!(locked.queued(), 0);
    assert_eq!(locked.state.runtime.next_source_seq, seq);
    assert!(locked.state.runtime.unresolved_attempt.is_none());
    assert!(!locked.detached_execution);
    assert!(locked.native.is_some());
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
        assert_eq!(
            authorized_records(&locked, &setup)[0]["calls"][0]["result"],
            0
        );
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
    assert_eq!(
        authorized_records(&locked, &setup)[1]["calls"][0]["result"],
        4
    );
    assert_eq!(
        authorized_records(&locked, &setup)[1]["events"][0]["kind"],
        "runtime.inbox"
    );
    assert_eq!(
        authorized_records(&locked, &setup)[1]["boundary"][0]["method"],
        guest_read::REPLY
    );
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        NativeEngine::with_profile(wasm, &setup["manifest"]["budgets"], 8_388_608, 65_536, true)
            .unwrap();
    let hashes = runtime
        .replay(authorized_records(&locked, &setup), &mut engine)
        .unwrap();
    assert_eq!(
        locked
            .replay_guest_read_segment(&setup["inputs"]["trace_id"])
            .unwrap(),
        hashes
    );

    assert_eq!(
        hashes.last().unwrap(),
        authorized_records(&locked, &setup)[1]["output_hash"]
            .as_str()
            .unwrap()
    );
}

#[test]
fn guest_read_segment_replay_refuses_detached_reservation_before_wamr() {
    use coglet_engine::{Engine as _, GuestMemory, Host, Limits, StepBudget, StepInput};
    use coglet_engine_wamr::{EntryError, Wamr};
    use std::time::{Duration, Instant};

    struct NoGuest;
    impl Host for NoGuest {
        fn call(
            &mut self,
            _: &str,
            _: &str,
            _: &[u64],
            _: &mut dyn GuestMemory,
            _: &mut StepBudget,
        ) -> coglet_engine::Result<u32> {
            panic!("the lock holder must refuse its own guest entry");
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (mut setup, wasm, catalog) = fixture(true);
    setup["initial_timers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"e".repeat(32),"at":1}));
    setup["initial_effect_ids"]["timers"]
        .as_array_mut()
        .unwrap()
        .push(json!("e".repeat(32)));
    let service = service(&dir.path().join("wal"), &setup, catalog);
    session(&service, 1).pump_dispatch(0).unwrap();
    let mut locked = service.lock().unwrap();
    let trace_id = &setup["inputs"]["trace_id"];
    let hashes = locked.replay_guest_read_segment(trace_id).unwrap();
    assert_eq!(hashes.len(), 1);
    let context = json!({"trace_id":trace_id,"logical_time":1,"seed":7,
        "budgets":setup["manifest"]["budgets"],"grants":[OP],"boundary":[]});
    let run = locked.prepare_detached(&context).unwrap().unwrap();
    assert!(locked.state.runtime.unresolved_attempt.is_none());

    let wamr = Wamr::interpreter().allow_read();
    let limits = Limits {
        compute_mode: coglet_engine_wamr::COMPUTE_MODE.into(),
        compute: 100_000,
        memory_pages: 2,
        host_bytes: 100_000,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    let module = wamr.load(&wasm, &limits).unwrap();
    let holder = wamr.instantiate(&module, limits).unwrap();
    let result = holder.handle_at_entry(
        StepInput {
            events: vec![0x80],
            step: 0,
            logical_time: 0,
            seed: 0,
        },
        &mut NoGuest,
        || {
            // This callback holds WAMR. Without the reservation guard, replay
            // reaches WAMR reentry and fails differently on this thread.
            assert_eq!(
                locked.replay_guest_read_segment(trace_id),
                Err("runtime execution already reserved".into())
            );
            Err("test lock holder finished")
        },
    );
    assert!(matches!(
        result,
        Err(EntryError::Refused("test lock holder finished"))
    ));
    drop(run);
    locked.detached_execution = false;
    assert_eq!(locked.replay_guest_read_segment(trace_id).unwrap(), hashes);
}

#[test]
fn guest_read_recovery_rejects_retained_frame_deadline_substitution() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    send(
        &mut session,
        "grants",
        json!({"epoch":2,"entries":[{"coglet":OWNER,"operations":[OP],
            "resources":["fixture.sensor_owner"],"expires":1_100}],
            "correlation_id":"4".repeat(32)}),
    );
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
    assert_eq!(pending.request().unwrap().deadline, 500_000);
    assert_eq!(pending.source.expires, 100);
    assert_eq!(deadline, 1_100);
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
    assert_eq!(authorized_records(&locked, &setup)[0]["status"], "aborted");
    assert_eq!(
        authorized_records(&locked, &setup)[0]["calls"][0]["result"],
        0
    );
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
fn guest_read_final_send_refuses_epoch_cut_after_dequeue() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    for cut in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let adapter = session(&service, 1);
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let mut adapter = adapter.with_output_gate(gate.clone());
        adapter.pump_dispatch(0).unwrap();
        let frame = adapter.pop().unwrap();
        {
            let mut locked = service.lock().unwrap();
            let original = &locked.state.guest_read_attempts[&"a".repeat(32)];
            assert_eq!(hex::decode(&original.frame).unwrap(), frame);
            if cut {
                locked.record_surface_epoch(SURFACE, 2).unwrap();
                assert_eq!(locked.surface_epoch(SURFACE), 2);
            }
        }
        let (mut writer, mut peer) = UnixStream::pair().unwrap();
        crate::socket::write_dequeued_frame(&mut writer, &adapter, Some(&gate), &frame).unwrap();
        assert!(gate.is_open());
        drop(writer);
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).unwrap();
        if cut {
            assert!(bytes.is_empty());
        } else {
            assert_eq!(&bytes[..4], &(frame.len() as u32).to_be_bytes());
            assert_eq!(&bytes[4..], frame);
        }
    }
}

#[test]
fn guest_read_c_abi_copy_holds_coordinator_and_refuses_prior_eligibility_after_cut() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for cut in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        let expected = adapter.front().unwrap().to_vec();
        if cut {
            service
                .lock()
                .unwrap()
                .record_surface_epoch(SURFACE, 2)
                .unwrap();
        }
        let copied = Arc::new(AtomicBool::new(false));
        let observed = copied.clone();
        let coordinator = service.clone();
        let mut link = crate::ffi::CogletSurfaceLink::for_read_copy_test(
            adapter,
            Box::new(move || {
                assert!(matches!(
                    coordinator.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                observed.store(true, Ordering::SeqCst);
            }),
        );
        let mut output = vec![0xcc; expected.len()];
        let mut n = usize::MAX;
        let status = unsafe {
            crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
        };
        if cut {
            assert_eq!(status, 1);
            assert_eq!(n, 0);
            assert_eq!(output, vec![0xcc; expected.len()]);
            assert!(!copied.load(Ordering::SeqCst));
        } else {
            assert_eq!(status, 0);
            assert_eq!(n, expected.len());
            assert_eq!(output, expected);
            assert!(copied.load(Ordering::SeqCst));
        }
    }
}

#[test]
fn guest_read_c_abi_post_copy_cut_preserves_next_unpublished_frame() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    let expected = adapter.front().unwrap().to_vec();
    let correlation = "7".repeat(32);
    send(
        &mut adapter,
        "health",
        json!({"state":"ready","clock":1000,"pending":0,"correlation_id":correlation}),
    );
    let mut link = crate::ffi::CogletSurfaceLink::for_read_copy_test(adapter, Box::new(|| {}));
    let coordinator = service.clone();
    link.after_read_copy_test(Box::new(move || {
        coordinator
            .lock()
            .unwrap()
            .record_surface_epoch(SURFACE, 2)
            .unwrap();
    }));
    let mut output = vec![0xcc; expected.len()];
    let mut n = usize::MAX;
    let status = unsafe {
        crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
    };
    assert_eq!(status, 0);
    assert_eq!(output, expected);
    let mut output = vec![0; 4096];
    let status = unsafe {
        crate::ffi::coglet_surface_recv(&mut link, output.as_mut_ptr(), output.len(), &mut n)
    };
    assert_eq!(status, 0);
    let next: Value = coglet_types::decode_profile(&output[..n])
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(next["type"], "health");
    assert_eq!(next["body"]["correlation_id"], correlation);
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
    let (setup, _, catalog) = build_fixture(abort, SURFACE, true);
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
    assert_eq!(
        authorized_records(&locked, &setup)[0]["calls"][0]["result"],
        2
    );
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
            .seal_guest_read_boundary(&setup["inputs"]["trace_id"], 0, &[ordinary], &|_, _| Ok(()))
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
    let mut terminal = json!({"id":id,"index":0,"sender":OWNER,"event":{
        "source":OWNER,"kind":guest_read::REPLY,"seq":0,"logical_time":0,
        "correlation_id":"b".repeat(32),"payload":{"id":id,"ok":true,"snapshot":1,"value":{}}
    }});
    let line = format!("{terminal}\n");
    let change = json!({"actor":format!("hub:{}", "f".repeat(64)),"target":OWNER,
        "audit_id":id,"ticket":null,"method":"hub.inbox","path":"/data/inbox.jsonl",
        "before":null,"after":hex::encode(line)});
    let error = runtime
        .seal_boundary_inner(&setup["inputs"]["trace_id"], 0, &[change])
        .unwrap_err();
    assert!(error.contains("dedicated runtime boundary"));
    terminal["id"] = json!(guest_read::inbox_identity(&json!(OWNER), &id).unwrap());
    let mut imported = setup.clone();
    imported["initial_files"]["/data/inbox.jsonl"] = json!(hex::encode(format!("{terminal}\n")));
    assert!(
        Runtime::from_fixture(&imported)
            .err()
            .unwrap()
            .contains("tombstone")
    );
    imported["initial_reads"] = json!({"ids":[id],"pending":{}});
    Runtime::from_fixture(&imported).unwrap();
    imported.as_object_mut().unwrap().remove("initial_reads");
    imported["manifest"]
        .as_object_mut()
        .unwrap()
        .remove("execution_profile");
    imported["manifest"]["version"] = json!("1.0");
    assert!(
        Runtime::from_fixture(&imported)
            .err()
            .unwrap()
            .contains("tombstone")
    );
    setup["initial_db_revision"] = json!(0);
    assert!(Runtime::from_fixture(&setup).is_err());
}

#[test]
fn guest_read_transport_tombstone_exhaustion_terminalizes_without_resampling() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut adapter = session(&service, 1);
    // Exhaust the actual native API, consuming each result without evicting
    // any correlation tombstone. No test-only production limit override.
    for index in 0..4096 {
        let correlation = format!("{index:032x}");
        adapter
            .request_read(OWNER, OP, json!({}), &correlation, 500_000, 0)
            .unwrap();
        adapter.pop().unwrap();
        send(
            &mut adapter,
            "read_reply",
            json!({"correlation_id":correlation,"ok":true,"value":{},"snapshot":9}),
        );
        assert!(adapter.take_read_result(OWNER, 0).unwrap()["ok"] == true);
    }
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(inbox(&locked).len(), 1);
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"],
        guest_read::failure(&json!("a".repeat(32)), "unavailable"),
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert_eq!(locked.queued(), 1);
}

#[test]
fn guest_read_expiry_and_revoke_during_release_encoding_sanitize_candidate() {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    for revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let gate = crate::OutputGate::new_closed();
        gate.enable().unwrap();
        let mut adapter = session(&service, 1).with_output_gate(gate.clone());
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();

        let clock = Arc::new(AtomicU64::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        {
            let mut locked = service.lock().unwrap();
            let sample = clock.clone();
            locked.test_clock_sample = Some(Arc::new(move || {
                Ok(("guest-read-test".into(), sample.load(Ordering::SeqCst)))
            }));
            let calls = calls.clone();
            locked.store.during_encode = Some(Box::new(move || {
                // First encoding persists private preparation. The second
                // prepares the exact terminal frame, before release custody.
                if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    if revoke {
                        gate.revoke().unwrap();
                    } else {
                        clock.store(500_000, Ordering::SeqCst);
                    }
                }
            }));
        }
        reply(&mut adapter, json!({}));
        let locked = service.lock().unwrap();
        assert!(calls.load(Ordering::SeqCst) >= 3);
        let messages = inbox(&locked);
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["event"]["payload"],
            guest_read::failure(
                &json!("a".repeat(32)),
                if revoke {
                    "permission_denied"
                } else {
                    "deadline_exceeded"
                },
            )
        );
        assert_eq!(locked.queued(), 1);
        assert!(locked.state.guest_read_attempts.is_empty());
        assert!(locked.state.guest_read_preparations.is_empty());
    }
}

#[test]
fn guest_read_crash_after_prepare_recovers_only_uncertain_terminal() {
    const CHILD_WAL: &str = "COGLET_GUEST_READ_PREPARE_CRASH_WAL";
    let (setup, _, catalog) = fixture(false);
    if let Some(path) = std::env::var_os(CHILD_WAL) {
        let service = service(Path::new(&path), &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();
        let encodes = std::sync::atomic::AtomicUsize::new(0);
        service.lock().unwrap().store.during_encode = Some(Box::new(move || {
            if encodes.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                std::process::exit(71);
            }
        }));
        reply(&mut adapter, json!({}));
        panic!("release encode was never reached");
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "execution::guest_read_tests::guest_read_crash_after_prepare_recovers_only_uncertain_terminal",
        ])
        .env(CHILD_WAL, &path)
        .output()
        .unwrap();
    assert_eq!(status.status.code(), Some(71), "{status:?}");
    {
        let wal = DurableStore::open(&path).unwrap();
        let saved = wal.state().unwrap();
        let id = "a".repeat(32);
        assert_eq!(saved["guest_read_preparations"][&id]["snapshot"], 9);
        assert!(saved["guest_read_attempts"][&id].is_object());
        assert!(saved["staged_boundary"].is_null());
        assert_eq!(wal.records().len(), 1);
    }
    let reopened = service(&path, &setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    let messages = inbox(&locked);
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0]["event"]["payload"],
        guest_read::failure(&json!("a".repeat(32)), "unavailable"),
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert!(locked.state.guest_read_preparations.is_empty());
    assert_eq!(
        authorized_records(&locked, &setup)[1]["events"][0]["kind"],
        "runtime.inbox"
    );
}

#[test]
fn guest_read_original_source_fields_are_checked_individually() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    let locked = service.lock().unwrap();
    let original = &locked.state.runtime.reads.pending[&"a".repeat(32)];
    let request = original.request().unwrap();
    assert_eq!(
        locked
            .guest_read_failure(&adapter, original, &request, 0)
            .unwrap(),
        None
    );
    for pointer in [
        "/source/pin/surface",
        "/source/pin/coglet",
        "/source/pin/epoch",
        "/source/pin/revision",
        "/source/pin/operations",
        "/source/pin/resources",
        "/source/reads",
        "/source/expires",
        "/code_hash",
        "/manifest_hash",
        "/installed_revision",
    ] {
        let mut changed = json!(original);
        let field = changed.pointer_mut(pointer).unwrap();
        *field = match field {
            Value::Number(_) => json!(0),
            Value::Array(_) => json!([]),
            Value::String(text) if text.contains(':') => {
                let (prefix, _) = text.split_once(':').unwrap();
                json!(format!("{prefix}:{}", "f".repeat(64)))
            }
            Value::String(_) => json!("f".repeat(64)),
            _ => panic!("unexpected pin field"),
        };
        let changed = serde_json::from_value(changed).unwrap();
        assert_eq!(
            locked
                .guest_read_failure(&adapter, &changed, &request, 0)
                .unwrap(),
            Some("permission_denied"),
            "{pointer}",
        );
    }
}

#[test]
fn guest_read_private_archive_crosses_segment_and_replays_without_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let service = service(&path, &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();

    let first = &setup["inputs"]["trace_id"];
    let second = json!("9".repeat(32));
    let (predecessor, successor) = {
        let mut locked = service.lock().unwrap();
        let denied = locked.export_guest_read_archive(first, &|owner, trace| {
            assert_eq!(owner, OWNER);
            assert_eq!(trace, first);
            Err("archive authorization refused".into())
        });
        assert_eq!(denied.unwrap_err(), "archive authorization refused");

        let change = json!({"actor":format!("hub:{}", "f".repeat(64)), "target":OWNER,
            "audit_id":"8".repeat(32),"ticket":null,"method":"manage.write",
            "path":"/data/segment","before":null,"after":"01"});
        locked
            .seal_guest_read_boundary(first, 0, &[change], &|_, _| Ok(()))
            .unwrap();
        locked.start_segment(&second).unwrap();
        assert!(locked.export_segment(first).is_err());
        assert!(locked.records().is_empty());
        assert_eq!(authorized_records(&locked, &setup).len(), 2);
        assert!(
            locked
                .guest_read_records(&second, &|owner, trace| {
                    assert_eq!(owner, OWNER);
                    assert_eq!(trace, &second);
                    Ok(())
                })
                .unwrap()
                .is_empty()
        );
        let predecessor = locked
            .export_guest_read_archive(first, &|_, _| Ok(()))
            .unwrap();
        let successor = locked
            .export_guest_read_archive(&second, &|_, _| Ok(()))
            .unwrap();
        (predecessor, successor)
    };
    drop(adapter);
    drop(service);
    std::fs::remove_file(path).unwrap();

    let decode = |bytes: &[u8]| -> Value {
        coglet_types::decode_profile(bytes)
            .unwrap()
            .deserialized()
            .unwrap()
    };
    let previous = decode(&predecessor);
    let next = decode(&successor);
    let id = "a".repeat(32);
    assert!(previous["final_read_attempts"][&id].is_object());
    assert_eq!(
        next["initial_read_attempts"],
        previous["final_read_attempts"]
    );
    assert_eq!(next["final_read_attempts"], next["initial_read_attempts"]);
    assert_eq!(next["initial_reads"], previous["final_reads"]);
    assert!(Runtime::import_trace_with_profile(&next, crate::ContractProfile::Surface02).is_err());

    let replay = |bytes: &[u8], pin: &str| {
        Runtime::replay_guest_read_archive(bytes, pin, crate::ContractProfile::Surface02)
    };
    let hashes = replay(&predecessor, &digest(&predecessor)).unwrap();
    assert_eq!(hashes.len(), 2);
    assert_eq!(
        hashes.last().unwrap(),
        previous["final_hash"].as_str().unwrap()
    );
    assert!(replay(&successor, &digest(&successor)).unwrap().is_empty());

    for (pointer, replacement) in [
        ("/final_read_attempts".to_owned(), json!({})),
        ("/contract_profile".to_owned(), json!("surface-0.1")),
        (
            format!("/initial_read_attempts/{id}/surface_at"),
            json!(1001),
        ),
        (format!("/final_read_attempts/{id}/sent_at"), json!(1)),
        (
            format!("/final_reads/pending/{id}/installed_revision"),
            json!("f".repeat(64)),
        ),
        ("/final_reads".to_owned(), json!({"ids":[],"pending":{}})),
    ] {
        let mut mutation = next.clone();
        *mutation.pointer_mut(&pointer).unwrap() = replacement;
        let bytes = cbor(&mutation).unwrap();
        assert!(replay(&bytes, &digest(&successor)).is_err(), "{pointer}");
        assert!(replay(&bytes, &digest(&bytes)).is_err(), "{pointer}");
    }
}

#[test]
fn guest_read_exact_inbox_bytes_drive_followup_and_independent_replay() {
    for snapshot in [9, 8] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wal");
        let (setup, _, catalog) = build_fixture(false, SURFACE, true);
        let service = service(&path, &setup, catalog);
        let mut adapter = session(&service, 1);
        adapter.pump_dispatch(0).unwrap();
        adapter.pop().unwrap();
        send(
            &mut adapter,
            "read_reply",
            json!({"correlation_id":"b".repeat(32),"ok":true,"value":{},"snapshot":snapshot}),
        );
        adapter.pump_dispatch(0).unwrap();
        let witness = adapter.pop();
        let (archive, hashes) = {
            let locked = service.lock().unwrap();
            let records = authorized_records(&locked, &setup);
            assert_eq!(records.len(), 2);
            if snapshot == 9 {
                let frame = witness.unwrap_or_else(|| {
                    panic!(
                        "missing witness; inbox {}, step {}",
                        json!(inbox(&locked)),
                        records[1]
                    )
                });
                let message: Value = coglet_types::decode_profile(&frame)
                    .unwrap()
                    .deserialized()
                    .unwrap();
                assert_eq!(message["type"], "read");
                assert_eq!(message["body"]["correlation_id"], "f".repeat(32));
                assert_eq!(records[1]["calls"][0]["result"], 0);
            } else {
                assert!(witness.is_none());
                assert_eq!(records[1]["calls"], json!([]));
            }
            let hashes = records
                .iter()
                .map(|r| r["output_hash"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            let archive = locked
                .export_guest_read_archive(&setup["inputs"]["trace_id"], &|_, _| Ok(()))
                .unwrap();
            (archive, hashes)
        };
        drop(adapter);
        drop(service);
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            Runtime::replay_guest_read_archive(
                &archive,
                &digest(&archive),
                crate::ContractProfile::Surface02
            )
            .unwrap(),
            hashes,
        );
    }
}

#[cfg(feature = "device")]
#[test]
fn guest_read_signed_code_revision_retains_exposure_and_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::Wasm);
}

#[cfg(feature = "device")]
#[test]
fn guest_read_signed_auxiliary_code_cut_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::Auxiliary);
}

#[cfg(feature = "device")]
#[test]
fn guest_read_signed_same_code_generation_denies_old_reply() {
    signed_code_cut_denies_old_reply(CodeCut::GenerationOnly);
}

#[cfg(feature = "device")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeCut {
    Wasm,
    Auxiliary,
    GenerationOnly,
}

#[cfg(feature = "device")]
fn signed_code_cut_denies_old_reply(cut: CodeCut) {
    let dir = tempfile::tempdir().unwrap();
    let (mut setup, _, catalog) = fixture(false);
    setup["initial_files"]["/code/aux.txt"] = json!("00");
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .remove("/data/count");
    let path = dir.path().join("wal");
    let key = iroh::SecretKey::from_bytes(&[37; 32]);
    let router = key.public().to_string();
    let sign = |mut patch: Value| {
        let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
            .unwrap()
            .preimage(&router, OWNER)
            .unwrap();
        patch["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
        patch
    };
    let initial_code: BTreeMap<String, String> = setup["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(path, bytes)| {
            Some((
                path.strip_prefix("/code/")?.to_owned(),
                bytes.as_str().unwrap().to_owned(),
            ))
        })
        .collect();
    let initial_tree = coglet_proto::manage_patch::code_tree_hash(&initial_code).unwrap();
    let root_patch = sign(json!({
        "revision":initial_tree,"generation":1,"signature":"0".repeat(128),
        "files":initial_code.iter().map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
            .collect::<Vec<_>>(),
    }));
    // Catalog-pinned installed fixtures must establish their managed binding
    // in the first frame, not adopt an earlier unmanaged pinned bootstrap.
    let original = configured_service(
        RuntimeService::open_for_install_with_catalog(
            &path,
            &setup,
            8,
            catalog.clone(),
            (
                &json!({"live_commit":initial_tree,"initial":initial_tree,
                "target":OWNER,"router":router,"patch":root_patch}),
                &"0".repeat(32),
                &ReceiptScope {
                    actor: "patch-owner".into(),
                    ticket: None,
                    method: "hub.install".into(),
                },
            ),
            None,
            &|| Ok(0),
        )
        .unwrap(),
        &setup,
    );
    original.lock().unwrap().managed_start().unwrap();
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    let dequeued = adapter.pop().unwrap();

    let mut replacement = if cut == CodeCut::Wasm {
        fixture(true).0
    } else {
        setup.clone()
    };
    replacement["initial_files"]["/code/aux.txt"] = json!(if cut == CodeCut::Auxiliary {
        "01"
    } else {
        "00"
    });
    let new_code: serde_json::Map<String, Value> = replacement["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/code/"))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect();
    let relative_code = new_code
        .iter()
        .map(|(path, value)| {
            (
                path.strip_prefix("/code/").unwrap().to_owned(),
                value.as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let (second, attempt) = {
        let mut locked = original.lock().unwrap();
        let (_, base, generation) = locked.managed_patch_basis().unwrap();
        assert_eq!(base, initial_tree);
        assert_eq!(generation, 1);
        let original_pin = locked.guest_read_installed_revision().unwrap();
        let changes = new_code
            .iter()
            .filter(|(path, _)| match cut {
                CodeCut::Wasm => true,
                CodeCut::Auxiliary => *path == "/code/aux.txt",
                // A signed patch must have at least one entry. Reapply the
                // identical bytes to advance only the installed generation.
                CodeCut::GenerationOnly => *path == "/code/bin/step.wasm",
            })
            .map(|(path, value)| json!({"path":path.strip_prefix("/code/").unwrap(),"bytes":value}))
            .collect::<Vec<_>>();
        let tree = coglet_proto::manage_patch::code_tree_hash(&relative_code).unwrap();
        assert_eq!(base == tree, cut == CodeCut::GenerationOnly);
        let patch = sign(json!({"base":base,
            "revision":tree,
            "generation":2,"files":changes,"signature":"0".repeat(128)}));
        let revision = CodeRevision::from_patch(
            json!({"contract_profile":setup["contract_profile"],
                "manifest":replacement["manifest"],"initial_files":new_code}),
            patch,
            router.clone(),
            "1".repeat(32),
            "2".repeat(64),
            ReceiptScope {
                actor: "patch-owner".into(),
                ticket: None,
                method: "manage.patch".into(),
            },
        );
        let receipt = locked.complete_code_revision(&revision, &|| Ok(0)).unwrap();
        assert_eq!(receipt["state"], "applied");
        let first = &setup["inputs"]["trace_id"];
        let second = locked.state.runtime.trace_id.clone().unwrap();
        let before = locked
            .export_guest_read_archive(first, &|_, _| Ok(()))
            .unwrap();
        let after = locked
            .export_guest_read_archive(&second, &|_, _| Ok(()))
            .unwrap();
        let decode = |bytes: &[u8]| -> Value {
            coglet_types::decode_profile(bytes)
                .unwrap()
                .deserialized()
                .unwrap()
        };
        let (before, after) = (decode(&before), decode(&after));
        assert_eq!(
            before["code_hash"] != after["code_hash"],
            cut == CodeCut::Wasm
        );
        assert_eq!(before["manifest_hash"], after["manifest_hash"]);
        assert_eq!(before["final_reads"], after["initial_reads"]);
        assert_eq!(
            before["records"][0]["read_context"]["installed_revision"],
            json!(original_pin)
        );
        let pin = &after["initial_reads"]["pending"]["a".repeat(32)]["installed_revision"];
        assert_eq!(pin, &json!(original_pin));
        assert_ne!(pin, &json!(locked.guest_read_installed_revision().unwrap()));
        assert_eq!(
            before["final_read_attempts"],
            after["initial_read_attempts"]
        );
        assert!(after["initial_read_attempts"]["a".repeat(32)].is_object());
        (second, after["initial_read_attempts"].clone())
    };
    use std::io::Read;
    let (mut writer, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
    crate::socket::write_dequeued_frame(&mut writer, &adapter, None, &dequeued).unwrap();
    drop(writer);
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty(), "read escaped after the signed code cut");
    reply(&mut adapter, json!({}));
    {
        let locked = original.lock().unwrap();
        assert_eq!(
            inbox(&locked)[0]["event"]["payload"],
            guest_read::failure(&json!("a".repeat(32)), "permission_denied")
        );
        assert!(locked.state.guest_read_attempts.is_empty());
    }
    drop(adapter);
    drop(original);
    // Recovery validates the predecessor's final bindings and recognizes the
    // successor's durable permission-denied terminal.
    let mut reopened_setup = setup.clone();
    reopened_setup["inputs"]["trace_id"] = second.clone();
    let reopened = service(&path, &reopened_setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    let bytes = locked
        .export_guest_read_archive(&second, &|_, _| Ok(()))
        .unwrap();
    let trace: Value = coglet_types::decode_profile(&bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(trace["initial_read_attempts"], attempt);
    assert_eq!(trace["final_read_attempts"], json!({}));
}
