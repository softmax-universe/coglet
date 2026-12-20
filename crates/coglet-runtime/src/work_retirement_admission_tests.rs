//! Synthetic signed-install custody, not a live original executor proof.
use super::*;
use crate::WorkRetirementBinding;

fn fixture(
    install_id: char,
) -> (
    tempfile::TempDir,
    DeviceHandler,
    Value,
    WorkRetirementBinding,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = setup();
    s["initial_actions"] = json!([]);
    s["manifest"]["subscriptions"] = json!([]);
    s["manifest"]["required_capabilities"] = json!([]);
    s["manifest"]["exclusive_outputs"] = json!([]);
    s["manifest"]["budgets"]["memory_pages"] = json!(2);
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
    let provenance = json!({"version":"2.0","source_tree":"ab".repeat(32),
        "recipe_sha256":"11".repeat(32),"policy_sha256":"22".repeat(32),
        "transform_sha256":"33".repeat(32),"original_sha256":digest(&wasm),"rewritten_sha256":digest(&wasm)});
    let files = BTreeMap::from([
        (
            "manifest.json".to_owned(),
            hex::encode(serde_json::to_vec(&s["manifest"]).unwrap()),
        ),
        ("bin/step.wasm".into(), hex::encode(&wasm)),
        (
            "build/provenance.cbor".into(),
            hex::encode(crate::cbor(&provenance).unwrap()),
        ),
    ]);
    s["initial_files"] = json!(
        files
            .iter()
            .map(|(p, b)| (format!("/code/{p}"), b.clone()))
            .collect::<BTreeMap<_, _>>()
    );
    let raw = include_str!("../../../spec/catalogs/intent.catalog.v2.json");
    let pin: TargetPin =
        serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":raw,"sha256":digest(raw.as_bytes())}}))
        .unwrap();
    let h = DeviceHandler::new_for_work_recovery(
        DeviceConfig {
            hub: iroh::SecretKey::from_bytes(&[11; 32]).public(),
            device: iroh::SecretKey::from_bytes(&[12; 32]).public(),
            wal_root: dir.path().join("wal"),
            quarantine: dir.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":s["manifest"]["id"],"operations":[],"resources":[]}),
            kill_switch: None,
            targets: BTreeMap::from([(
                s["manifest"]["id"].as_str().unwrap().to_owned(),
                pin.clone(),
            )]),
            adapter: None,
            profile: None,
        },
        Authority::open(dir.path().join("authority.db")).unwrap(),
        dir.path().join("unused-validator"),
        Arc::new(|| Some(1)),
    )
    .unwrap();
    let coglet = s["manifest"]["id"].as_str().unwrap();
    use coglet_proto::manage_patch::{Patch, code_tree_hash};
    let key = iroh::SecretKey::from_bytes(&[11; 32]);
    let tree = code_tree_hash(&files).unwrap();
    let mut patch = json!({"revision":tree,"generation":1,"signature":"00".repeat(64),
        "files":files.iter().map(|(p,b)|json!({"path":p,"bytes":b})).collect::<Vec<_>>()});
    let preimage = Patch::from_value(patch.clone())
        .unwrap()
        .preimage(&key.public().to_string(), coglet)
        .unwrap();
    patch["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
    let mut identity = json!({"initial":tree,"live_commit":tree,"patch":patch,
        "router":key.public().to_string(),"target":coglet});
    identity["config"] = json!({"grants":h.effective_grants(coglet).unwrap()});
    let p = h.wal(coglet);
    create_private_dir(p.parent().unwrap()).unwrap();
    let scope = ReceiptScope {
        actor: "local".into(),
        ticket: None,
        method: "hub.install".into(),
    };
    let service = RuntimeService::open_for_install_with_catalog(
        &p,
        &s,
        QUEUE,
        pin.extension_catalog().unwrap(),
        (&identity, &install_id.to_string().repeat(32), &scope),
        None,
        &|| Ok(1),
    )
    .unwrap();
    let request = json!({"request":"1".repeat(32),"owner":format!("coglet:{}","e".repeat(64)),
        "executor":coglet,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":16,
        "deadline":378159776747_u64,"kind":"remember","text":"synthetic note"});
    let link = json!({"fixture":"original-link"});
    let b = WorkRetirementBinding {
        request_digest: digest(&crate::cbor(&request).unwrap()),
        request,
        link_digest: digest(&crate::cbor(&link).unwrap()),
        link,
        witness_digest: "b".repeat(64),
        local_deadline: 378159776747,
        native_identity: identity.clone(),
        native_install_binding: json!({"identity":identity,"install_receipt":service.managed_install_receipt().unwrap(),
            "install_scope":{"actor":"local","method":"hub.install"}}),
    };
    drop(service);
    (dir, h, s, b)
}

#[tokio::test]
async fn work_retirement_admission_retains_canonical_lock_and_exact_install_across_store_failure() {
    let (_dir, h, _s, b) = fixture('a');
    let p = h.wal(b.request["executor"].as_str().unwrap());
    let before = std::fs::read(&p).unwrap();
    let admission = h
        .admit_original_work_retirement(b.request["executor"].as_str().unwrap())
        .await
        .unwrap();
    let composed = admission
        .bind_original_work(
            b.request.clone(),
            b.link.clone(),
            b.witness_digest.clone(),
            b.local_deadline,
        )
        .unwrap();
    assert_eq!(composed, b);
    // Merely composing binding data writes nothing and confers no receipt.
    assert_eq!(std::fs::read(&p).unwrap(), before);
    let mut foreign = b.request.clone();
    foreign["executor"] = json!(format!("coglet:{}", "f".repeat(64)));
    assert!(
        admission
            .bind_original_work(
                foreign,
                b.link.clone(),
                b.witness_digest.clone(),
                b.local_deadline,
            )
            .is_err()
    );
    assert!(
        h.with_original_work_retirement(&admission, &b, false, |_| Ok(()))
            .is_err()
    );
    assert_eq!(std::fs::read(&p).unwrap(), before);
    // Simulated Store commit failure: the callback runs only AFTER the native
    // barrier, retaining WAL custody; the barrier must survive that error.
    assert_eq!(
        h.with_original_work_retirement::<()>(&admission, &b, true, |r| {
            assert_eq!(r.binding(), &b);
            let (router, device) = r.custodian().unwrap();
            assert_eq!(router, h.inner.config.hub.to_string());
            assert_eq!(device, h.inner.config.device.to_string());
            assert!(
                DurableStore::open_completed(&p)
                    .err()
                    .unwrap()
                    .contains("WAL already owned")
            );
            Err("Store commit failed".into())
        })
        .unwrap_err(),
        "Store commit failed"
    );
    let barrier = std::fs::read(&p).unwrap();
    assert_ne!(barrier, before);
    for install in [false, true] {
        h.with_original_work_retirement(&admission, &b, install, |r| {
            assert_eq!(r.binding(), &b);
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), barrier);
    }
    assert!(
        h.share_service(b.request["executor"].as_str().unwrap())
            .is_none()
    );
    drop(admission);
    let store = DurableStore::open_completed(&p).unwrap();
    assert!(store.records().is_empty());
    assert_eq!(store.state().unwrap()["runtime"]["step"], 0);
    assert_eq!(
        store.state().unwrap()["work_retirements"]["1".repeat(32)],
        serde_json::to_value(&b).unwrap()
    );
}

#[tokio::test]
async fn work_retirement_admission_refuses_foreign_install_same_code_target_without_writes() {
    let (_first, _h, _s, original) = fixture('a');
    let (_second, h, _s, other) = fixture('c');
    assert_eq!(original.native_identity, other.native_identity);
    assert_ne!(
        original.native_install_binding,
        other.native_install_binding
    );
    let p = h.wal(original.request["executor"].as_str().unwrap());
    let before = std::fs::read(&p).unwrap();
    let admission = h
        .admit_original_work_retirement(original.request["executor"].as_str().unwrap())
        .await
        .unwrap();
    assert!(
        h.with_original_work_retirement(&admission, &original, true, |_| Ok(()))
            .unwrap_err()
            .contains("binding mismatch")
    );
    assert_eq!(std::fs::read(&p).unwrap(), before);
    assert!(
        h.share_service(original.request["executor"].as_str().unwrap())
            .is_none()
    );
}

#[tokio::test]
async fn work_retirement_admission_authenticates_retained_code_not_only_identity() {
    for mode in ["code", "manifest"] {
        let (_dir, h, mut s, b) = fixture('a');
        if mode == "code" {
            s["initial_files"]["/code/extra.txt"] = json!("00");
        } else {
            s["manifest"]["budgets"]["max_events"] = json!(8);
        }
        let target = b.request["executor"].as_str().unwrap();
        let p = h.wal(target);
        // Synthetic valid WAL with real signed identity but unauthenticated
        // projection: the old self-comparison incorrectly admitted this.
        std::fs::remove_file(&p).unwrap();
        drop(
            RuntimeService::open_for_install_with_catalog(
                &p,
                &s,
                QUEUE,
                h.pin(target).unwrap().extension_catalog().unwrap(),
                (
                    &b.native_identity,
                    &"a".repeat(32),
                    &ReceiptScope {
                        actor: "local".into(),
                        ticket: None,
                        method: "hub.install".into(),
                    },
                ),
                None,
                &|| Ok(1),
            )
            .unwrap(),
        );
        let before = std::fs::read(&p).unwrap();
        let err = h
            .admit_original_work_retirement(target)
            .await
            .err()
            .unwrap();
        assert!(err.contains("retained code differs"), "{mode}: {err}");
        assert_eq!(before, std::fs::read(&p).unwrap());
    }
}

#[tokio::test]
async fn work_retirement_admission_refuses_incomplete_corrupt_symlink_or_owned_wal_without_repair()
{
    for case in ["empty", "torn", "corrupt", "owned", "symlink", "missing"] {
        let (_dir, h, _s, b) = fixture('a');
        let p = h.wal(b.request["executor"].as_str().unwrap());
        let mut owner = None;
        match case {
            "empty" => std::fs::write(&p, []).unwrap(),
            "torn" => std::fs::OpenOptions::new()
                .append(true)
                .open(&p)
                .unwrap()
                .write_all(&[0, 1])
                .unwrap(),
            "corrupt" => {
                let mut bytes = std::fs::read(&p).unwrap();
                bytes[0] ^= 1;
                std::fs::write(&p, bytes).unwrap();
            }
            "owned" => owner = Some(DurableStore::open_completed(&p).unwrap()),
            "symlink" => {
                #[cfg(unix)]
                {
                    let dst = p.with_extension("original");
                    std::fs::rename(&p, &dst).unwrap();
                    std::os::unix::fs::symlink(dst, &p).unwrap();
                }
                #[cfg(not(unix))]
                continue;
            }
            "missing" => std::fs::remove_file(&p).unwrap(),
            _ => unreachable!(),
        }
        let before = std::fs::read(&p).ok();
        let err = h
            .admit_original_work_retirement(b.request["executor"].as_str().unwrap())
            .await
            .err()
            .expect("invalid original WAL admitted");
        assert_eq!(std::fs::read(&p).ok(), before, "{case}: {err}");
        assert!(
            h.share_service(b.request["executor"].as_str().unwrap())
                .is_none()
        );
        drop(owner);
    }
}
