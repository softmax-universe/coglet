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

fn read_fixture() -> (
    tempfile::TempDir,
    Value,
    Arc<Mutex<RuntimeService>>,
    SurfaceSession,
) {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let adapter = session(&service, 1);
    (dir, setup, service, adapter)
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

// Included behavior groups retain fully qualified test names and share fixtures.
include!("guest_read_tests/authorization.rs");
include!("guest_read_tests/replay.rs");
include!("guest_read_tests/release.rs");
include!("guest_read_tests/recovery.rs");
include!("guest_read_tests/archive.rs");
include!("guest_read_tests/code_cut.rs");
include!("guest_read_tests/capacity.rs");
