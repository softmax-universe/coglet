//! Repeated managed admission reuses the qualified module, not guest instances.
use super::*;
use crate::RuntimeService;

fn fixture() -> (tempfile::TempDir, Value, RuntimeService, NativeSchedule) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    let (engine, inputs, _) = super::tests::pin_fixture();
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&engine.code));
    let raw = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&engine.code));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    setup["manifest"]["budgets"] = inputs["budgets"].clone();
    setup["inputs"]["budgets"] = inputs["budgets"].clone();
    let root = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    let config = NativeSchedule {
        trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
        seed: 0,
        runtime_bytes: 8_388_608,
        stack_bytes: 65_536,
    };
    service.enable_native(config.clone()).unwrap();
    let pause_id = "e".repeat(32);
    let pause = json!({"method":"manage.pause","target":setup["manifest"]["id"],"correlation_id":pause_id,"timeout_ms":5000,"context":{"actor":format!("hub:{}", "1".repeat(64))},"params":{}});
    service.receiver_admit(&pause).unwrap();
    service.receiver_apply(&pause_id, &|| Ok(())).unwrap();
    (root, setup, service, config)
}

fn mark(service: &mut RuntimeService) {
    service.native.as_mut().unwrap().1.test_before_wamr = Some(Box::new(|_| {}));
}
fn marked(service: &RuntimeService) -> bool {
    service
        .native
        .as_ref()
        .unwrap()
        .1
        .test_before_wamr
        .is_some()
}

#[test]
fn hundred_managed_steps_reuse_module_and_recover_wal() {
    let (root, setup, mut service, config) = fixture();
    if let Some(rows) = std::env::var("COGLET_PROFILE_INBOX_ROWS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
    {
        // Profiling-only seed after managed installation (which requires empty data).
        let mut raw = Vec::new();
        for index in 0..rows {
            let source = format!("hub:{}", "1".repeat(64));
            let id = format!("{:032x}", index + 1_000_000);
            let line = json!({"id":id,"index":index,"sender":source,"event":{"source":source,"kind":"test.message","seq":index,"logical_time":10,"payload":{"pad":"x".repeat(100)},"correlation_id":id}});
            raw.extend(serde_json::to_vec(&line).unwrap());
            raw.push(b'\n');
        }
        let mut files = service.state.runtime.files.files().clone();
        files.insert("/data/inbox.jsonl".into(), hex::encode(raw));
        service.state.runtime.files = crate::Snapshot::new(files).unwrap();
        service
            .store
            .commit(&serde_json::to_value(&service.state).unwrap(), None)
            .unwrap();
    }
    let shared = std::sync::Arc::new(std::sync::Mutex::new(service));
    for step in 1..=100 {
        let started = std::time::Instant::now();
        let id = format!("{step:032x}");
        let (run, schedule, mut engine) = {
            let mut service = shared.lock().unwrap();
            mark(&mut service);
            service.enable_native(config.clone()).unwrap();
            assert!(marked(&service), "step {step} rebuilt the qualified engine");
            // Remove the identity sentinel before entering the real interpreter.
            service.native.as_mut().unwrap().1.test_before_wamr = None;
            let request = json!({"method":"manage.step","target":setup["manifest"]["id"],"correlation_id":id,"timeout_ms":5000,"context":{"actor":format!("hub:{}", "1".repeat(64))},"params":{}});
            service.receiver_admit(&request).unwrap();
            service
                .receiver_prepare_native_step(&id, &json!([]), &|| Ok(()))
                .unwrap()
                .unwrap()
        };
        RuntimeService::execute_detached(&shared, run, &mut engine, &|f| f(), &|_, _| Ok(()))
            .unwrap();
        shared
            .lock()
            .unwrap()
            .receiver_restore_native(&id, schedule, engine)
            .unwrap();
        if std::env::var_os("COGLET_PROFILE_INBOX_ROWS").is_some() && step % 25 == 0 {
            eprintln!("step {step}: {:?}", started.elapsed());
        }
    }
    let service = shared.lock().unwrap();
    assert_eq!(service.records().len(), 100);
    assert!(service.records().iter().all(|r| r["status"] == "committed"));
    let snapshot = service.receiver_snapshot().files.clone();
    drop(service);
    drop(shared);
    let mut reopened = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    assert_eq!(reopened.records().len(), 100);
    assert_eq!(reopened.receiver_snapshot().files, snapshot);
    assert!(reopened.native.is_none());
    reopened.enable_native(config.clone()).unwrap();
    mark(&mut reopened);
    reopened.enable_native(config).unwrap();
    assert!(marked(&reopened));
}

#[test]
fn native_cache_rechecks_guards_and_invalidates_changed_admission() {
    let (_root, _setup, mut service, config) = fixture();
    mark(&mut service);
    let mut wrong = config.clone();
    wrong.trace_id = "invalid".into();
    assert!(service.enable_native(wrong).is_err());
    assert!(marked(&service));
    service.detached_execution = true;
    assert!(service.enable_native(config.clone()).is_err());
    service.detached_execution = false;
    assert!(marked(&service));
    let mut changed = config.clone();
    changed.seed += 1;
    service.enable_native(changed.clone()).unwrap();
    assert!(!marked(&service));
    mark(&mut service);
    service.state.runtime.manifest["budgets"]["compute"] = json!(200_000);
    service.enable_native(changed.clone()).unwrap();
    assert!(!marked(&service));
    mark(&mut service);
    changed.runtime_bytes *= 2;
    service.enable_native(changed.clone()).unwrap();
    assert!(!marked(&service));
    mark(&mut service);
    let replacement = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) nop i32.const 0))").unwrap();
    let mut files = service.state.runtime.files.files().clone();
    files.insert("/code/bin/step.wasm".into(), hex::encode(replacement));
    service.state.runtime.files = crate::Snapshot::new(files).unwrap();
    service.enable_native(changed).unwrap();
    assert!(!marked(&service));
}
