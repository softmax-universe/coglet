use super::*;
fn fixture() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.0");
    setup
}
fn pin(s: &Value) -> GatewayOriginPin {
    GatewayOriginPin::from_setup(s, s["inputs"]["trace_id"].as_str().unwrap().into()).unwrap()
}
fn open(p: &Path, s: &Value) -> RuntimeService {
    RuntimeService::open_with_gateway_origin(p, s, 8, Some(pin(s))).unwrap()
}
fn bytes(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}
#[test]
fn gateway_origin_surface02_is_explicit_and_profile_bound() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut s = fixture();
    s["contract_profile"] = json!("surface-0.2");
    let explicit = pin(&s);
    let encoded = serde_json::to_value(&explicit).unwrap();
    assert_eq!(encoded["contract_profile"], "surface-0.2");
    for unsupported in [Value::Null, json!("surface-0.3")] {
        let mut malformed = encoded.clone();
        malformed["contract_profile"] = unsupported;
        assert!(serde_json::from_value::<GatewayOriginPin>(malformed).is_err());
    }
    let mut legacy = encoded.clone();
    legacy.as_object_mut().unwrap().remove("contract_profile");
    let legacy: GatewayOriginPin = serde_json::from_value(legacy).unwrap();
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(legacy)).is_err());
    assert!(bytes(&p).is_empty());
    // An interrupted bootstrap is not adoptable, even with corrected pins.
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(explicit.clone())).is_err());
    let p = d.path().join("fresh-wal");
    let service = open(&p, &s);
    assert_eq!(
        service.contract_profile(),
        crate::ContractProfile::Surface02
    );
    drop(service);
    let before = bytes(&p);
    let mut wrong = encoded;
    wrong["contract_profile"] = json!("surface-0.1");
    let wrong = serde_json::from_value(wrong).unwrap();
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(wrong)).is_err());
    assert_eq!(bytes(&p), before);
    assert_eq!(open(&p, &s).gateway_origin(), Some(&explicit));
    // Existing surface-0.1 policy serialization stays byte-shape compatible.
    let old = serde_json::to_value(pin(&fixture())).unwrap();
    assert!(old.get("contract_profile").is_none());
    assert_eq!(old.as_object().unwrap().len(), 5);
}

#[test]
fn gateway_origin_step_reopen_and_durable_no_downgrade() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let s = fixture();
    let mut service = open(&p, &s);
    service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
    let result = service
        .run_next(
            &s["inputs"],
            &mut MockEngine::new(s["guest_script"].clone()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["trace_id"], pin(&s).trace_id);
    drop(service);
    let before = bytes(&p);
    assert!(RuntimeService::open(&p, &s, 8).is_err());
    assert_eq!(bytes(&p), before);
    let mut wrong = pin(&s);
    wrong.trace_id = "f".repeat(32);
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(wrong)).is_err());
    assert_eq!(bytes(&p), before);
    let service = open(&p, &s);
    assert_eq!(service.gateway_origin(), Some(&pin(&s)));
    assert_eq!(service.store.records().len(), 1);
}
#[test]
fn gateway_origin_first_attempt_seal_and_segment_refuse_before_wal_effect() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let s = fixture();
    let mut service = open(&p, &s);
    service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
    let before = bytes(&p);
    let mut wrong = s["inputs"].clone();
    wrong["trace_id"] = json!("f".repeat(32));
    assert!(
        service
            .run_next(&wrong, &mut MockEngine::new(s["guest_script"].clone()))
            .unwrap_err()
            .contains("gateway origin")
    );
    assert!(
        service
            .seal_boundary(&wrong["trace_id"], 0, &[])
            .unwrap_err()
            .contains("gateway origin")
    );
    assert!(
        service
            .start_segment(&s["inputs"]["trace_id"])
            .unwrap_err()
            .contains("gateway origin")
    );
    #[cfg(feature = "device")]
    assert!(
        service
            .fence_new_code(&"e".repeat(32))
            .unwrap_err()
            .contains("gateway origin")
    );
    assert_eq!(bytes(&p), before);
}
#[test]
fn gateway_origin_code_manifest_tree_target_mismatch_before_initial_frame() {
    let s = fixture();
    for field in ["code_hash", "manifest_hash", "code_tree_hash", "coglet"] {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("wal");
        let mut v = serde_json::to_value(pin(&s)).unwrap();
        v[field] = json!("f".repeat(64));
        assert!(
            RuntimeService::open_with_gateway_origin(
                &p,
                &s,
                8,
                Some(serde_json::from_value(v).unwrap())
            )
            .is_err()
        );
        assert!(bytes(&p).is_empty());
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut changed = s.clone();
    changed["initial_files"]["/code/extra"] = json!("00");
    assert!(RuntimeService::open_with_gateway_origin(&p, &changed, 8, Some(pin(&s))).is_err());
    assert!(bytes(&p).is_empty());
}
#[test]
fn gateway_origin_attempt_trace_adoption_and_recovery() {
    struct Unknown;
    impl Engine for Unknown {
        fn execute(&mut self, _: &Value, _: &mut StepHost) -> Result<EngineReport> {
            Err("unknown".into())
        }
    }
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = RuntimeService::open(&p, &s, 8).unwrap();
    service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
    let mut wrong = s["inputs"].clone();
    wrong["trace_id"] = json!("f".repeat(32));
    assert!(service.run_next(&wrong, &mut Unknown).is_err());
    assert!(service.state.runtime.unresolved_attempt.is_some());
    drop(service);
    let before = bytes(&p);
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(pin(&s))).is_err());
    assert_eq!(bytes(&p), before);
    let p = d.path().join("pinned");
    let mut service = open(&p, &s);
    service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
    assert!(service.run_next(&s["inputs"], &mut Unknown).is_err());
    let before = bytes(&p);
    assert!(
        service
            .recover_attempt(&json!({"trace_id":"f".repeat(32)}))
            .unwrap_err()
            .contains("gateway origin")
    );
    assert_eq!(bytes(&p), before);
    let mut r = Runtime::from_fixture(&s).unwrap();
    let record = r
        .step(
            &s["inputs"],
            &mut MockEngine::new(s["guest_script"].clone()),
        )
        .unwrap()["journal"]
        .clone();
    service.recover_attempt(&record).unwrap();
    drop(service);
    assert_eq!(open(&p, &s).store.records().len(), 1);
}
#[test]
fn gateway_origin_legacy_and_staged_refusal_before_upgrade() {
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = RuntimeService::open(&p, &s, 8).unwrap();
    let mut old = s.clone();
    old["manifest"]["version"] = json!("0.1");
    historical_scope(true, || {
        service.state.runtime = Runtime::from_fixture(&old).unwrap();
        service
            .store
            .commit(&serde_json::to_value(&service.state).unwrap(), None)
            .unwrap();
    });
    drop(service);
    let before = bytes(&p);
    assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(pin(&s))).is_err());
    assert_eq!(bytes(&p), before);
    let p = d.path().join("pinned");
    let mut service = open(&p, &s);
    let mut r = service.state.runtime.clone();
    r.manifest["id"] = json!("coglet:foreign");
    service.state.staged_boundary = Some(StagedBoundary {
        changes: vec![],
        runtime: r,
    });
    assert!(
        RuntimeService::validate_gateway_origin(
            &service.state,
            std::iter::empty(),
            service.gateway_origin()
        )
        .is_err()
    );
    service.state.runtime.manifest["version"] = json!("0.1");
    let before = bytes(&p);
    assert!(
        service
            .upgrade_hash_if_ready()
            .unwrap_err()
            .contains("gateway origin")
    );
    assert_eq!(bytes(&p), before);
}
#[test]
fn gateway_origin_empty_segment_disabled_and_historical_schema_controls() {
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = RuntimeService::open(&p, &s, 8).unwrap();
    assert!(service.gateway_origin().is_none());
    service
        .state
        .completed_segments
        .push(trace::CompletedSegment {
            initial_setup: s.clone().into(),
            trace_id: s["inputs"]["trace_id"].clone(),
            end: 0,
            successor_trace: None,
            code_revision: None,
            hash_upgrade: false,
            final_read_attempts: Default::default(),
        });
    assert!(
        RuntimeService::validate_gateway_origin(&service.state, std::iter::empty(), Some(&pin(&s)))
            .unwrap_err()
            .contains("completed segments")
    );
    assert!(
        RuntimeService::validate_gateway_origin(&service.state, std::iter::empty(), None).is_ok()
    );
    service.state.completed_segments.clear();
    let saved = serde_json::to_value(&service.state).unwrap();
    assert!(saved.get("gateway_origin").is_none());
    let _: ServiceState = serde_json::from_value(saved).unwrap();
}
#[cfg(feature = "native-engine")]
#[test]
fn gateway_origin_wrong_schedule_before_engine_effect() {
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = open(&p, &s);
    let before = bytes(&p);
    let schedule = native_engine::NativeSchedule {
        trace_id: "f".repeat(32),
        seed: 1,
        runtime_bytes: 1_048_576,
        stack_bytes: 65_536,
    };
    assert!(
        service
            .enable_native(schedule)
            .unwrap_err()
            .contains("gateway origin")
    );
    assert!(service.native.is_none());
    assert_eq!(bytes(&p), before);
}

#[test]
fn gateway_origin_new_code_refuses_without_wal_effect_and_retains_failed_receipt() {
    let mut s = fixture();
    s["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = RuntimeService::open_configured(
        &p,
        &s,
        8,
        TrustedExtensionCatalog::without_artifact(crate::ContractProfile::Surface01),
        Some((
            &json!({"live_commit":"0".repeat(40)}),
            &"f".repeat(32),
            None,
        )),
        Some(pin(&s)),
        &|| Ok(0),
    )
    .unwrap();
    let revision = CodeRevision {
        patch: None,
        router: None,
        target: None,
        setup: json!({"manifest":s["manifest"], "initial_files":s["initial_files"]}),
        signed_ref: json!({"statement":{"new":"1".repeat(40),"generation":1}}),
        operation_id: "1".repeat(32),
        intent: "1".repeat(64),
        scope: ReceiptScope {
            actor: "hub:test".into(),
            ticket: None,
            method: crate::retired_method::RetiredMethod::CodePush
                .as_str()
                .into(),
        },
    };
    let before = bytes(&p);
    assert!(
        service
            .apply_code_revision(&revision, &|| panic!("must refuse before gate"))
            .unwrap_err()
            .contains("gateway origin")
    );
    assert_eq!(bytes(&p), before);
    assert!(!service.code_pending());
    let receipt = service
        .complete_code_revision(&revision, &|| panic!("must refuse before gate"))
        .unwrap();
    assert_eq!(receipt["state"], "failed");
    assert!(service.state.completed_segments.is_empty());
    let before = bytes(&p);
    assert_eq!(
        service
            .apply_code_revision(&revision, &|| panic!("receipt retry must not gate"))
            .unwrap(),
        receipt
    );
    assert_eq!(bytes(&p), before);
    drop(service);
    let mut reopened = open(&p, &s);
    assert_eq!(
        reopened
            .apply_code_revision(&revision, &|| panic!(
                "reopened receipt retry must not gate"
            ))
            .unwrap(),
        receipt
    );
}

#[cfg(feature = "device")]
#[test]
fn gateway_origin_install_gate_cannot_leave_unmanaged_policy_frame() {
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let scope = ReceiptScope {
        actor: "hub:test".into(),
        ticket: None,
        method: "hub.install".into(),
    };
    let result = RuntimeService::open_for_install(
        &p,
        &s,
        8,
        (
            &json!({"live_commit":"0".repeat(40)}),
            &"f".repeat(32),
            &scope,
        ),
        Some(pin(&s)),
        &|| Err("expired gate".into()),
    );
    assert!(result.is_err());
    assert!(bytes(&p).is_empty());
}

#[cfg(feature = "native-engine")]
#[test]
fn gateway_origin_real_native_pending_record_discovery_and_reopen() {
    native_pending_record_discovery_and_reopen(crate::ContractProfile::Surface01);
}

#[cfg(feature = "native-engine")]
#[test]
fn gateway_origin_surface02_native_pending_record_discovery_and_reopen() {
    native_pending_record_discovery_and_reopen(crate::ContractProfile::Surface02);
}

#[cfg(feature = "native-engine")]
fn native_pending_record_discovery_and_reopen(profile: crate::ContractProfile) {
    let mut s = fixture();
    s["contract_profile"] = serde_json::to_value(profile).unwrap();
    if profile == crate::ContractProfile::Surface02 {
        s["inputs"]["events"][0]["kind"] = json!("softmax.app.focus_changed");
    }
    let request = json!({"id":"4".repeat(32),"correlation_id":"4".repeat(32),
        "capability":"llm.complete","model":"subscription","input":{"prompt":"synthetic origin discovery"}});
    let request_bytes = cbor(&request).unwrap();
    let log_bytes =
        cbor(&json!({"level":"info","message":"synthetic origin control","fields":{}})).unwrap();
    let escape = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|b| format!("\\{b:02x}"))
            .collect::<String>()
    };
    let wasm = wat::parse_str(format!(
        r#"(module
      (import "coglet_v0" "llm" (func $llm (param i32 i32) (result i32)))
      (import "coglet_v0" "log" (func $log (param i32 i32) (result i32)))
      (memory (export "memory") 1 2)
      (data (i32.const 0) "{}") (data (i32.const 512) "{}")
      (func (export "abi_alloc") (param i32) (result i32) i32.const 4096)
      (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
        i32.const 0 i32.const {} call $llm drop
        i32.const 512 i32.const {} call $log drop i32.const 0))"#,
        escape(&request_bytes),
        escape(&log_bytes),
        request_bytes.len(),
        log_bytes.len()
    ))
    .unwrap();
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let raw = hex::decode(
        s["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance = crate::profile_codec::decode_build_record(&raw).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    s["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    s["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    s["manifest"]["budgets"]["compute"] = json!(100_000);
    s["manifest"]["budgets"]["wall_time_us"] = json!(2_000_000);
    s["inputs"]["budgets"] = s["manifest"]["budgets"].clone();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("wal");
    let mut service = open(&p, &s);
    service
        .enable_native(native_engine::NativeSchedule {
            trace_id: pin(&s).trace_id,
            seed: 1,
            runtime_bytes: 1_048_576,
            stack_bytes: 65_536,
        })
        .unwrap();
    let (_, mut engine) = service.native.take().unwrap();
    service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
    let result = service
        .run_next(&s["inputs"], &mut engine)
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(result["journal"]["trace_id"], pin(&s).trace_id);
    assert_eq!(result["journal"]["code_hash"], pin(&s).code_hash);
    assert_eq!(result["journal"]["llm_requests"], json!([request]));
    assert!(
        service.receipt_trace().unwrap().is_none(),
        "unanswered request must not be archived as settled"
    );
    let expected_record = result["journal"].clone();
    let read_record = |service: &RuntimeService| {
        let mut offset = 0;
        let mut raw = String::new();
        loop {
            let page = service.receiver_read("@step/0", offset, 127).unwrap();
            raw.push_str(page["text"].as_str().unwrap());
            let next = page["next_offset"].as_u64().unwrap();
            assert!(next > offset);
            offset = next;
            if page["eof"] == true {
                break;
            }
        }
        serde_json::from_str::<Value>(&raw).unwrap()
    };
    assert_eq!(read_record(&service), expected_record);
    assert!(
        service.log_highwater() > 0,
        "actual synthetic guest log import must persist"
    );
    drop(service);
    let reopened = open(&p, &s);
    assert_eq!(reopened.store.records().len(), 1);
    assert!(reopened.receipt_trace().unwrap().is_none());
    assert_eq!(read_record(&reopened), expected_record);
    assert!(reopened.log_highwater() > 0);
}

#[test]
fn gateway_origin_same_trace_seal_and_real_predecessor_reopen_controls() {
    let s = fixture();
    let d = tempfile::tempdir().unwrap();
    for pinned in [false, true] {
        let p = d
            .path()
            .join(if pinned { "pinned" } else { "unrestricted" });
        let mut service = if pinned {
            open(&p, &s)
        } else {
            RuntimeService::open(&p, &s, 8).unwrap()
        };
        service.enqueue(s["inputs"]["events"][0].clone()).unwrap();
        service
            .run_next(
                &s["inputs"],
                &mut MockEngine::new(s["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        let trace = s["inputs"]["trace_id"].clone();
        let change = json!({"actor":format!("hub:{}", "3".repeat(64)),
            "audit_id":"d".repeat(32),"ticket":null,"method":"manage.write",
            "target":s["manifest"]["id"],"path":"/data/origin-control",
            "before":null,"after":"01"});
        service
            .seal_boundary(
                &trace,
                s["inputs"]["logical_time"].as_u64().unwrap(),
                &[change],
            )
            .unwrap();
        let before = bytes(&p);
        let successor = json!("e".repeat(32));
        if pinned {
            assert!(
                service
                    .start_segment(&successor)
                    .unwrap_err()
                    .contains("gateway origin")
            );
            assert_eq!(bytes(&p), before);
            drop(service);
            let reopened = open(&p, &s);
            assert!(reopened.state.runtime.sealed);
        } else {
            service.start_segment(&successor).unwrap();
            drop(service);
            let before = bytes(&p);
            assert!(RuntimeService::open_with_gateway_origin(&p, &s, 8, Some(pin(&s))).is_err());
            assert_eq!(bytes(&p), before);
            assert_eq!(
                RuntimeService::open(&p, &s, 8)
                    .unwrap()
                    .state
                    .completed_segments
                    .len(),
                1
            );
        }
    }
}
