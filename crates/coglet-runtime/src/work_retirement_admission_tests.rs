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
    let raw = include_str!("../../../spec/catalogs/intent.catalog.v2.json");
    let pin: TargetPin =
        serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":raw,"sha256":digest(raw.as_bytes())}}))
        .unwrap();
    let h = handler(dir.path(), &s, pin.clone());
    let coglet = s["manifest"]["id"].as_str().unwrap();
    let mut identity = identity(&s, 11);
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
    assert!(
        h.with_original_work_retirement(&b, false, |_| Ok(()))
            .is_err()
    );
    assert_eq!(std::fs::read(&p).unwrap(), before);
    // Simulated Store commit failure: the callback runs only AFTER the native
    // barrier, retaining WAL custody; the barrier must survive that error.
    assert_eq!(
        h.with_original_work_retirement::<()>(&b, true, |r| {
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
        h.with_original_work_retirement(&b, install, |r| {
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
    assert!(
        h.with_original_work_retirement(&original, true, |_| Ok(()))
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
            .with_original_work_retirement(&b, true, |_| Ok(()))
            .unwrap_err();
        assert_eq!(std::fs::read(&p).ok(), before, "{case}: {err}");
        assert!(
            h.share_service(b.request["executor"].as_str().unwrap())
                .is_none()
        );
        drop(owner);
    }
}
