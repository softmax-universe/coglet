use super::*;
use crate::execution::ReceiptScope;
use std::io::Write;

const RAW: &str = include_str!("../examples/trusted-extension-catalog.json");
fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["version"] = json!("1.0");
    s["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    s
}
fn target(s: &Value, pinned_origin: bool) -> TargetPin {
    let mut target: TargetPin =
        serde_json::from_value(json!({"grant_generation":1,"delegation_generation":1,
        "trusted_extension_catalog":{"json":RAW,"sha256":digest(RAW.as_bytes())}}))
        .unwrap();
    if pinned_origin {
        let trace = s["inputs"]["trace_id"].as_str().unwrap().to_owned();
        target.gateway_origin =
            Some(crate::GatewayOriginPin::from_setup(s, trace.clone()).unwrap());
        target.native_schedule =
            Some(json!({"trace_id":trace,"runtime_bytes":1048576,"stack_bytes":65536,"seed":0}));
    }
    target
}
fn handler(dir: &Path, s: &Value, pin: TargetPin) -> DeviceHandler {
    let coglet = s["manifest"]["id"].as_str().unwrap().to_owned();
    DeviceHandler::new(
        DeviceConfig {
            hub: iroh::SecretKey::from_bytes(&[11; 32]).public(),
            device: iroh::SecretKey::from_bytes(&[12; 32]).public(),
            wal_root: dir.join("wal"),
            quarantine: dir.join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":s["manifest"]["id"],"operations":[],"resources":[]}),
            kill_switch: None,
            targets: BTreeMap::from([(coglet, pin)]),
            adapter: None,
            profile: None,
        },
        Authority::open(dir.join("authority.db")).unwrap(),
        dir.join("unused-validator"),
        Arc::new(|| Some(1)),
    )
    .unwrap()
}
fn install(p: &Path, s: &Value, pin: &TargetPin) {
    let identity = identity(s, 11);
    install_identity(p, s, pin, &identity);
}

fn identity(s: &Value, signer: u8) -> Value {
    let key = iroh::SecretKey::from_bytes(&[signer; 32]);
    let statement = json!({"purpose":"hub-ref", "hub":key.public().to_string(),
        "coglet":s["manifest"]["id"], "ref":"refs/heads/hub", "old":null,
        "new":"0".repeat(40), "archive_sha256":"0".repeat(64), "generation":1});
    let preimage = coglet_proto::signing::preimage("hub-ref", &statement).unwrap();
    json!({"initial":{"signer":key.public().to_string(), "statement":statement,
        "signature":hex::encode(key.sign(&preimage).to_bytes())}, "live_commit":"0".repeat(40)})
}

fn install_identity(p: &Path, s: &Value, pin: &TargetPin, identity: &Value) {
    create_private_dir(p.parent().unwrap()).unwrap();
    let service = RuntimeService::open_for_install_with_catalog(
        p,
        s,
        QUEUE,
        pin.extension_catalog().unwrap(),
        (
            identity,
            &"a".repeat(32),
            &ReceiptScope {
                actor: "local".into(),
                ticket: None,
                method: "hub.install".into(),
            },
        ),
        pin.gateway_origin.clone(),
        &|| Ok(1),
    )
    .unwrap();
    drop(service);
}

#[tokio::test]
async fn wal_admission_cold_install_retry_checks_identity_and_scope_before_repair() {
    use coglet_proto::manage_patch::{Patch, code_tree_hash};
    let mut s = setup();
    s["manifest"]["subscriptions"] = json!([]);
    s["manifest"]["required_capabilities"] = json!([]);
    s["manifest"]["exclusive_outputs"] = json!([]);
    s["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(
        wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap()
    ));
    let coglet = s["manifest"]["id"].as_str().unwrap();
    let key = iroh::SecretKey::from_bytes(&[11; 32]);
    let files: BTreeMap<String, String> = s["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(p, b)| {
            p.strip_prefix("/code/")
                .map(|p| (p.to_owned(), b.as_str().unwrap().to_owned()))
        })
        .collect();
    let make_patch = |generation| {
        let tree = code_tree_hash(&files).unwrap();
        let mut signed = json!({"revision":tree,"generation":generation,
            "signature":"00".repeat(64),"files":files.iter().map(|(p,b)|json!({"path":p,"bytes":b})).collect::<Vec<_>>()});
        let preimage = Patch::from_value(signed.clone())
            .unwrap()
            .preimage(&key.public().to_string(), coglet)
            .unwrap();
        signed["signature"] = json!(hex::encode(key.sign(&preimage).to_bytes()));
        InstallPatch {
            operation_id: "c".repeat(32),
            intent: "d".repeat(64),
            actor: "local".into(),
            ticket: None,
            request: json!({}),
            bytes: crate::cbor(&signed).unwrap(),
            signed,
            files: files.clone(),
            tree,
            generation,
            watermark: generation,
            grant_generation: 1,
            delegation_generation: 1,
        }
    };
    let proof = json!({"statement":{"generation":1}});
    for mode in ["identity", "actor", "ticket"] {
        for tail in [&[0, 1][..], &[0, 0, 0, 8, 0xa1][..]] {
            let dir = tempfile::tempdir().unwrap();
            let pin = target(&s, false);
            let h = handler(dir.path(), &s, pin.clone());
            let request = json!({"method":"hub.install","target":coglet,
                "correlation_id":"b".repeat(32),"params":{"delegation":proof},
                "context":{"actor":"local"},"timeout_ms":10000});
            let original = h
                .apply_install(coglet, &request, &s, &proof, &make_patch(1), &|| Ok(1))
                .unwrap();
            let p = h.wal(coglet);
            drop(h);
            std::fs::OpenOptions::new()
                .append(true)
                .open(&p)
                .unwrap()
                .write_all(tail)
                .unwrap();
            let before = std::fs::read(&p).unwrap();
            // Current-thread test has no await: background recovery cannot run
            // independently of this direct synchronous receiver admission.
            let cold = handler(dir.path(), &s, pin);
            let mut retry = request.clone();
            match mode {
                "actor" => retry["context"]["actor"] = json!("foreign"),
                "ticket" => retry["context"]["ticket"] = json!("e".repeat(32)),
                _ => {}
            }
            let patch = make_patch(if mode == "identity" { 2 } else { 1 });
            for _ in 0..2 {
                assert!(
                    cold.apply_install(coglet, &retry, &s, &proof, &patch, &|| Ok(1))
                        .is_err(),
                    "{mode}"
                );
                assert!(cold.share_service(coglet).is_none(), "{mode}");
                assert_eq!(std::fs::read(&p).unwrap(), before, "{mode}");
            }
            // A pre-admission deadline refusal also preserves the pending tail.
            assert!(
                cold.apply_install(coglet, &request, &s, &proof, &make_patch(1), &|| Err(
                    "unavailable".into()
                ))
                .is_err()
            );
            assert_eq!(std::fs::read(&p).unwrap(), before);
            assert!(cold.share_service(coglet).is_none());
            // Admission is sampled once, before repair. A hypothetical later
            // expired reply gate cannot turn the admitted recovery into refusal.
            let samples = std::cell::Cell::new(0);
            let gate = || {
                samples.set(samples.get() + 1);
                if samples.get() == 1 {
                    Ok(1)
                } else {
                    Err("unavailable".into())
                }
            };
            // The same cold handler still admits the original retry and owns
            // the repaired WAL continuously through its sole cached service.
            assert_eq!(
                cold.apply_install(coglet, &request, &s, &proof, &make_patch(1), &gate)
                    .unwrap(),
                original
            );
            assert_eq!(samples.get(), 1);
            assert!(cold.share_service(coglet).is_some());
            assert_eq!(std::fs::read(&p).unwrap().len() + tail.len(), before.len());
        }
    }
}

#[tokio::test]
async fn wal_admission_handler_established_tails_recover_into_sole_shared_service() {
    let s = setup();
    for tail in [&[0, 1][..], &[0, 0, 0, 8, 0xa1][..]] {
        let dir = tempfile::tempdir().unwrap();
        let pin = target(&s, false);
        let h = handler(dir.path(), &s, pin.clone());
        let coglet = s["manifest"]["id"].as_str().unwrap();
        let p = h.wal(coglet);
        install(&p, &s, &pin);
        let complete = std::fs::read(&p).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(tail)
            .unwrap();
        assert!(h.share_service(coglet).is_none());
        let recovered = h.original_setup(coglet).unwrap().unwrap();
        assert_eq!(recovered["manifest"], s["manifest"]);
        assert_eq!(recovered["initial_files"], s["initial_files"]);
        let shared = h.share_service(coglet).unwrap();
        assert!(Arc::ptr_eq(&shared, &h.open_service(coglet, &s).unwrap()));
        assert!(Arc::ptr_eq(&shared, &h.share_service(coglet).unwrap()));
        assert!(h.peek_identity(coglet).unwrap().is_object());
        assert_eq!(h.inner.services.lock().unwrap().len(), 1);
        assert_eq!(std::fs::read(&p).unwrap(), complete);
        assert!(DurableStore::open(&p).is_err());
        drop(shared);
        drop(h);
        drop(DurableStore::open_completed(&p).unwrap());
    }
}

#[tokio::test]
async fn wal_admission_handler_refusal_does_not_repair_or_cache_unbound_bytes() {
    let s = setup();
    for mode in [
        "empty",
        "header",
        "body",
        "unmanaged",
        "catalog",
        "corrupt",
        "unknown",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let pin = target(&s, false);
        let h = handler(dir.path(), &s, pin.clone());
        let coglet = s["manifest"]["id"].as_str().unwrap();
        let p = h.wal(coglet);
        create_private_dir(p.parent().unwrap()).unwrap();
        match mode {
            "empty" => std::fs::write(&p, []).unwrap(),
            "header" => std::fs::write(&p, [0, 1]).unwrap(),
            "body" => std::fs::write(&p, [0, 0, 0, 8, 0xa1]).unwrap(),
            "unmanaged" => drop(RuntimeService::open(&p, &s, QUEUE).unwrap()),
            "unknown" => std::fs::write(&p, [0, 0, 0, 1, 0xff]).unwrap(),
            _ => {
                let mut other = pin.clone();
                if mode == "catalog" {
                    let raw = format!("{RAW}\n");
                    other.trusted_extension_catalog = Some(TrustedExtensionCatalogPin {
                        sha256: digest(raw.as_bytes()),
                        json: raw,
                    });
                }
                install(&p, &s, &other);
                if mode == "corrupt" {
                    let mut bytes = std::fs::read(&p).unwrap();
                    *bytes.last_mut().unwrap() ^= 1;
                    std::fs::write(&p, bytes).unwrap();
                }
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&p)
                    .unwrap()
                    .write_all(&[0, 1])
                    .unwrap();
            }
        }
        let before = std::fs::read(&p).unwrap();
        for _ in 0..2 {
            assert!(h.original_setup(coglet).is_err(), "{mode}");
            assert!(h.peek_identity(coglet).is_err(), "{mode}");
            assert!(h.share_service(coglet).is_none());
            assert_eq!(std::fs::read(&p).unwrap(), before, "{mode}");
        }
    }
}

#[test]
fn wal_admission_install_first_frame_has_complete_original_binding() {
    let mut s = setup();
    for version in ["1.0", "0.1"] {
        s["manifest"]["version"] = json!(version);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("wal");
        crate::execution::hash_upgrade::historical_scope(version == "0.1", || {
            install(&p, &s, &target(&s, false));
        });
        let store = DurableStore::open_pending(&p, false).unwrap();
        let first = store.initial_state().unwrap();
        assert_eq!(first["catalog_pin"], digest(RAW.as_bytes()));
        assert!(first["managed"]["identity"].is_object());
        assert_eq!(
            first["runtime"]["initial_setup"]["manifest"]["id"],
            s["manifest"]["id"]
        );
    }
}

#[tokio::test]
async fn wal_admission_foreign_install_binding_refuses_before_repair_and_cache() {
    let s = setup();
    for foreign in ["router", "target"] {
        let dir = tempfile::tempdir().unwrap();
        let pin = target(&s, false);
        let h = handler(dir.path(), &s, pin.clone());
        let coglet = s["manifest"]["id"].as_str().unwrap();
        let p = h.wal(coglet);
        let mut identity_setup = s.clone();
        if foreign == "target" {
            identity_setup["manifest"]["id"] = json!(format!("coglet:{}", "f".repeat(64)));
        }
        let binding = identity(&identity_setup, if foreign == "router" { 13 } else { 11 });
        install_identity(&p, &s, &pin, &binding);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(&[0, 1])
            .unwrap();
        let before = std::fs::read(&p).unwrap();
        for _ in 0..2 {
            assert!(h.original_setup(coglet).is_err(), "{foreign}");
            assert!(h.peek_identity(coglet).is_err(), "{foreign}");
            assert!(h.share_service(coglet).is_none());
            assert_eq!(std::fs::read(&p).unwrap(), before, "{foreign}");
        }
    }
}

#[tokio::test]
async fn wal_admission_original_managed_binding_cannot_be_replaced_by_later_frame() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let pin = target(&s, false);
    install(&source, &s, &pin);
    let valid = DurableStore::open_completed(&source)
        .unwrap()
        .state()
        .unwrap()
        .clone();
    for mode in ["missing", "identity", "receipt", "scope", "replacement"] {
        let case = dir.path().join(mode);
        std::fs::create_dir(&case).unwrap();
        let h = handler(&case, &s, pin.clone());
        let coglet = s["manifest"]["id"].as_str().unwrap();
        let p = h.wal(coglet);
        create_private_dir(p.parent().unwrap()).unwrap();
        let mut first = valid.clone();
        match mode {
            "missing" => first["managed"] = Value::Null,
            "identity" => first["managed"]["identity"] = json!(42),
            "receipt" => first["managed"]["install_receipt"] = json!({}),
            "scope" => first["managed"]["install_scope"]["actor"] = json!("foreign"),
            "replacement" => {
                first["managed"]["install_receipt"]["operation_id"] = json!("e".repeat(32))
            }
            _ => unreachable!(),
        }
        let mut store = DurableStore::open(&p).unwrap();
        store.commit(&first, None).unwrap();
        store.commit(&valid, None).unwrap();
        drop(store);
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(&[0, 1])
            .unwrap();
        let before = std::fs::read(&p).unwrap();
        for _ in 0..2 {
            assert!(h.original_setup(coglet).is_err(), "{mode}");
            assert!(h.share_service(coglet).is_none());
            assert_eq!(std::fs::read(&p).unwrap(), before, "{mode}");
        }
    }
}

#[cfg(feature = "native-engine")]
#[tokio::test]
async fn wal_admission_handler_matching_origin_and_catalog_recover_torn_tails() {
    let s = setup();
    for tail in [&[0, 1][..], &[0, 0, 0, 8, 0xa1][..]] {
        let dir = tempfile::tempdir().unwrap();
        let pin = target(&s, true);
        let h = handler(dir.path(), &s, pin.clone());
        let coglet = s["manifest"]["id"].as_str().unwrap();
        let p = h.wal(coglet);
        install(&p, &s, &pin);
        let complete = std::fs::read(&p).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(tail)
            .unwrap();
        let recovered = h.original_setup(coglet).unwrap().unwrap();
        assert_eq!(recovered["manifest"], s["manifest"]);
        assert_eq!(recovered["initial_files"], s["initial_files"]);
        let service = h.share_service(coglet).unwrap();
        assert!(Arc::ptr_eq(&service, &h.open_service(coglet, &s).unwrap()));
        assert_eq!(
            service.lock().unwrap().gateway_origin(),
            pin.gateway_origin.as_ref()
        );
        assert_eq!(std::fs::read(&p).unwrap(), complete);
    }
}

#[cfg(feature = "native-engine")]
#[tokio::test]
async fn wal_admission_handler_origin_mismatch_preserves_torn_tail() {
    let s = setup();
    let dir = tempfile::tempdir().unwrap();
    let pin = target(&s, true);
    let h = handler(dir.path(), &s, pin.clone());
    let coglet = s["manifest"]["id"].as_str().unwrap();
    let p = h.wal(coglet);
    let mut foreign = pin.clone();
    foreign.gateway_origin.as_mut().unwrap().trace_id = "e".repeat(32);
    install(&p, &s, &foreign);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&p)
        .unwrap()
        .write_all(&[0, 1])
        .unwrap();
    let before = std::fs::read(&p).unwrap();
    for _ in 0..2 {
        assert!(h.original_setup(coglet).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), before);
        assert!(h.share_service(coglet).is_none());
    }
}
