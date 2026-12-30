use super::*;
use tempfile::TempDir;
#[path = "code_update_fence_tests.rs"]
mod fence_tests;

fn setup() -> Value {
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
        .retain(|p, _| !p.starts_with("/data/"));
    setup
}
fn revision(setup: &Value, n: u64) -> CodeRevision {
    let mut code = setup["initial_files"].clone();
    code["/code/revision.txt"] = json!(hex::encode(n.to_string()));
    CodeRevision {
        patch: None,
        router: None,
        target: None,
        setup: json!({"manifest": setup["manifest"], "initial_files": code}),
        signed_ref: json!({"statement":{"new":format!("{n:040x}"),"generation":n}}),
        operation_id: format!("{n:032x}"),
        intent: format!("{n:064x}"),
        scope: ReceiptScope {
            actor: "hub:test".into(),
            ticket: None,
            method: crate::retired_method::RetiredMethod::CodePush
                .as_str()
                .into(),
        },
    }
}
fn signed_patch(service: &RuntimeService, setup: &Value, n: u64) -> CodeRevision {
    let (mut files, base, _) = service.managed_patch_basis().unwrap();
    files.insert("revision.txt".into(), hex::encode(n.to_string()));
    let key = iroh::SecretKey::from_bytes(&[37; 32]);
    let router = key.public().to_string();
    let mut patch = json!({"base":base,
        "revision":coglet_proto::manage_patch::code_tree_hash(&files).unwrap(),
        "generation":n,"files":[{"path":"revision.txt","bytes":hex::encode(n.to_string())}],
        "signature":"0".repeat(128)});
    let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())
        .unwrap()
        .preimage(&router, setup["manifest"]["id"].as_str().unwrap())
        .unwrap();
    patch["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
    let initial: serde_json::Map<String, Value> = files
        .into_iter()
        .map(|(p, b)| (format!("/code/{p}"), json!(b)))
        .collect();
    CodeRevision::from_patch(
        json!({"manifest":setup["manifest"],"initial_files":initial}),
        patch,
        router,
        format!("{n:032x}"),
        format!("{n:064x}"),
        ReceiptScope {
            actor: "patch-owner".into(),
            ticket: None,
            method: "manage.patch".into(),
        },
    )
}

#[test]
fn signed_patch_cas_private_data_and_wal_recovery() {
    let root = TempDir::new().unwrap();
    let setup = setup();
    let mut service = service(&root, &setup);
    // Materialize private data through the existing real old-trace boundary.
    service.managed_start().unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let mut script = setup["guest_script"].clone();
    script["writes"]["/data/private"] = json!(hex::encode("preserved"));
    service
        .run_next(&setup["inputs"], &mut MockEngine::new(script))
        .unwrap()
        .unwrap();
    let revision = signed_patch(&service, &setup, 1);
    let receipt = service
        .complete_code_revision(&revision, &|| Ok(0))
        .unwrap();
    assert_eq!(receipt["state"], "applied");
    assert_eq!(
        service.managed_status()["live_tree"],
        revision.code_pin().clone()
    );
    assert_eq!(service.managed_status()["generation"], 1);
    assert!(service.managed_status().get("live_commit").is_none());
    assert_eq!(
        service.state.runtime.files.files()["/data/private"],
        hex::encode("preserved")
    );
    let encoded = serde_json::to_value(&revision).unwrap();
    assert!(encoded["signed_ref"].is_null());
    assert_eq!(encoded["patch"], revision.patch.clone().unwrap());
    drop(service);
    let mut service = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    assert_eq!(
        service
            .complete_code_revision(&revision, &|| panic!("must not reapply"))
            .unwrap(),
        receipt
    );
    let next = signed_patch(&service, &setup, 2);
    service.complete_code_revision(&next, &|| Ok(0)).unwrap();
    drop(service);
    let service = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    assert_eq!(service.managed_patch_basis().unwrap().2, 2);
    assert_eq!(
        service.state.runtime.files.files()["/data/private"],
        hex::encode("preserved")
    );
}

#[test]
fn signed_patch_refuses_detached_candidate_and_tampering_on_reconstruction() {
    let root = TempDir::new().unwrap();
    let setup = setup();
    let mut service = service(&root, &setup);
    let revision = signed_patch(&service, &setup, 1);
    let mut bad = revision.clone();
    bad.setup["initial_files"]["/code/forged"] = json!("aa");
    assert!(service.apply_code_revision(&bad, &|| Ok(0)).is_err());
    for field in ["signature", "base", "revision", "generation"] {
        let mut bad = revision.clone();
        bad.patch.as_mut().unwrap()[field] = if field == "generation" {
            json!(9)
        } else {
            json!("0".repeat(if field == "signature" { 128 } else { 64 }))
        };
        assert!(
            bad.successor(&service.state.runtime, &json!("a".repeat(32)))
                .is_err(),
            "{field}"
        );
    }
    let mut bad = revision.clone();
    bad.router = Some("0".repeat(64));
    assert!(
        bad.successor(&service.state.runtime, &json!("a".repeat(32)))
            .is_err()
    );
    service.apply_code_revision(&revision, &|| Ok(0)).unwrap();
    // A valid signed request prepared against an old exact tree cannot cut a new one.
    let mut stale = revision.clone();
    stale.operation_id = "9".repeat(32);
    assert!(service.apply_code_revision(&stale, &|| Ok(0)).is_err());
    let mut value = serde_json::to_value(&revision).unwrap();
    value.as_object_mut().unwrap().remove("patch");
    assert!(
        serde_json::from_value::<CodeRevision>(value)
            .unwrap()
            .successor(&service.state.runtime, &json!("b".repeat(32)))
            .is_err()
    );
}

fn service(root: &TempDir, setup: &Value) -> RuntimeService {
    let mut service = RuntimeService::open(&root.path().join("state.wal"), setup, 8).unwrap();
    service
        .managed_install(&json!({"live_commit":"0".repeat(40)}), &"f".repeat(32))
        .unwrap();
    service
}

#[test]
fn installed_push_preserves_private_data() {
    let root = TempDir::new().unwrap();
    let setup = setup();
    #[cfg(feature = "native-engine")]
    let setup = fence_tests::data_writer_setup(setup);
    let mut service = service(&root, &setup);
    service.managed_start().unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    #[cfg(not(feature = "native-engine"))]
    let mut engine = {
        let mut script = setup["guest_script"].clone();
        script["writes"]["/data/private"] = json!(hex::encode("keep me"));
        MockEngine::new(script)
    };
    #[cfg(feature = "native-engine")]
    let mut engine = native_engine::NativeEngine::new(
        hex::decode(
            setup["initial_files"]["/code/bin/step.wasm"]
                .as_str()
                .unwrap(),
        )
        .unwrap(),
        &setup["manifest"]["budgets"],
        8_388_608,
        65_536,
    )
    .unwrap();
    service
        .run_next(&setup["inputs"], &mut engine)
        .unwrap()
        .unwrap();
    let old_trace = setup["inputs"]["trace_id"].clone();
    let receipt = service
        .apply_code_revision(&revision(&setup, 1), &|| Ok(0))
        .unwrap();
    assert_eq!(receipt["state"], "applied");
    assert_eq!(receipt["operation_id"], format!("{:032x}", 1));
    assert_eq!(
        service.state.runtime.files.files()["/data/private"],
        hex::encode("keep me")
    );
    assert_eq!(
        service.managed_status()["live_commit"],
        format!("{:040x}", 1)
    );
    let old = service.export_segment(&old_trace).unwrap();
    assert_eq!(old["records"].as_array().unwrap().len(), 1);
    assert!(
        !old["initial_files"]
            .as_object()
            .unwrap()
            .contains_key("/code/revision.txt")
    );
    Runtime::import_trace(&old).unwrap();
    let current_id = service.state.runtime.trace_id.clone().unwrap();
    let new = service
        .export_trace(&current_id, service.state.runtime.time)
        .unwrap();
    Runtime::import_trace(&new).unwrap();
    assert_eq!(
        new["initial_files"]["/data/private"],
        hex::encode("keep me")
    );
    drop(service);
    let mut recovered = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    assert_eq!(
        recovered.managed_status()["live_commit"],
        format!("{:040x}", 1)
    );
    assert_eq!(
        recovered
            .apply_code_revision(&revision(&setup, 1), &|| panic!(
                "confirmed effect must not be retried"
            ))
            .unwrap(),
        receipt
    );
    assert_eq!(recovered.records().len(), 1);
}

#[test]
fn installed_code_multiple_stopped_cuts_keep_empty_segments_and_root_pin() {
    let root = TempDir::new().unwrap();
    let setup = setup();
    let mut service = service(&root, &setup);
    for n in 1..=3 {
        service
            .apply_code_revision(&revision(&setup, n), &|| Ok(0))
            .unwrap();
    }
    assert_eq!(service.state.completed_segments.len(), 3);
    assert_eq!(
        service.managed_setup(),
        service.state.completed_segments[0].initial_setup.as_ref()
    );
    drop(service);
    let service = RuntimeService::open(&root.path().join("state.wal"), &setup, 8).unwrap();
    assert_eq!(service.managed_status()["state"], "stopped");
    assert_eq!(
        service.managed_status()["live_commit"],
        format!("{:040x}", 3)
    );
    for segment in &service.state.completed_segments {
        Runtime::import_trace(&service.export_segment(&segment.trace_id).unwrap()).unwrap();
    }
}

#[test]
fn installed_code_cut_refuses_private_overlay_stale_generation_and_expired_gate() {
    let root = TempDir::new().unwrap();
    let setup = setup();
    let mut service = service(&root, &setup);
    let mut bad = revision(&setup, 1);
    bad.setup["initial_files"]["/data/stolen"] = json!("aa");
    assert!(service.apply_code_revision(&bad, &|| Ok(0)).is_err());
    assert!(
        service
            .apply_code_revision(&revision(&setup, 1), &|| Err("permission_denied".into()))
            .is_err()
    );
    assert_eq!(service.managed_status()["live_commit"], "0".repeat(40));
    service
        .apply_code_revision(&revision(&setup, 2), &|| Ok(0))
        .unwrap();
    assert!(
        service
            .apply_code_revision(&revision(&setup, 1), &|| Ok(0))
            .is_err()
    );
    assert_eq!(
        service.managed_status()["live_commit"],
        format!("{:040x}", 2)
    );
}
