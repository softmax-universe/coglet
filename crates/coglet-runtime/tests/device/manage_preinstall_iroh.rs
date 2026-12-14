//! Production DeviceHandler over encrypted iroh, with real filesystem code
//! validation. No Git helper, engine instantiation, installed activation, build
//! qualification or daemon-crash proof is claimed by this target.
#![cfg(feature = "device")]
use coglet_proto::{
    authority::{
        Authority, Grant, Scope,
        patches::{PatchOperation, PatchStore},
    },
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(req["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn files(coglet: &str) -> BTreeMap<String, String> {
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
    let manifest = json!({"version":"1.0","id":coglet,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":"fixture.interpreter","memory_pages":2,"wall_time_us":2000000,"max_events":16,"host_bytes":65536}});
    BTreeMap::from([
        ("bin/step.wasm".into(), hex::encode(&wasm)),
        (
            "build/provenance.cbor".into(),
            hex::encode(wire::encode(&record).unwrap()),
        ),
        (
            "manifest.json".into(),
            hex::encode(serde_json::to_vec(&manifest).unwrap()),
        ),
        ("payload".into(), hex::encode(vec![8; 80000])),
    ])
}
fn signed_patch(
    key: &SecretKey,
    coglet: &str,
    files: &BTreeMap<String, String>,
    generation: u64,
) -> Vec<u8> {
    let changes: Vec<_> = files
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value = json!({"revision":code_tree_hash(files).unwrap(),"generation":generation,"files":changes,"signature":"00".repeat(64)});
    let patch = Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(&patch.preimage(&key.public().to_string(), coglet).unwrap())
            .to_bytes()
    ));
    wire::encode(&value).unwrap()
}
fn request(hub: &SecretKey, coglet: &str, id: u8, bytes: &[u8]) -> Value {
    json!({"correlation_id":format!("{id:02x}").repeat(16),"method":"manage.patch","target":coglet,"params":{"size":bytes.len(),"sha256":hash(bytes)},"context":{"actor":format!("hub:{}",hub.public())},"timeout_ms":10000})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_manage_preinstall_validates_files_and_retains_exact_receipt() {
    let root = tempfile::tempdir().unwrap();
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    let device_key = SecretKey::from_bytes(&[4; 32]);
    let coglet_key = SecretKey::from_bytes(&[3; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .secret_key(device_key)
        .bind()
        .await
        .unwrap();
    // As in manage_install_iroh, qualify local encrypted protocol behavior
    // independently of unsigned-binary LAN UDP admission on the Mac runner.
    for endpoint in [&hub, &device] {
        let addr = endpoint.addr();
        let ips: Vec<_> = addr.ip_addrs().collect();
        assert!(
            !ips.is_empty(),
            "fixture must advertise a reachable address"
        );
        assert!(ips.iter().all(|addr| addr.ip().is_loopback()), "{addr:?}");
    }
    let listening = hub.clone();
    let accepted = tokio::spawn(async move { listening.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_session = Session::new(accepted.await.unwrap(), hub.id(), Role::Hub).unwrap();
    let device_session = Session::new(connection, device.id(), Role::Device).unwrap();
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grant = Grant {
        method: "manage.patch".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    };
    let receipt_grant = Grant {
        method: "hub.receipt".into(),
        ..grant.clone()
    };
    let invite = authority
        .issue_invite(
            hub.id(),
            Duration::from_secs(30),
            vec![grant.clone(), receipt_grant.clone()],
        )
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    authority
        .provision_scope(
            hub.id(),
            &Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: None,
            },
            &grant,
        )
        .unwrap();
    authority
        .provision_scope(
            hub.id(),
            &Scope {
                actor: format!("hub:{}", hub.id()),
                ticket: None,
            },
            &receipt_grant,
        )
        .unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["hub.receipt","manage.patch"]});
    // Both permissions are provisioned for the foreign actor: nondisclosure
    // must come from original ownership, not an accidentally missing grant.
    let foreign_actor = format!("hub:{}", SecretKey::from_bytes(&[9; 32]).public());
    for grant in [&grant, &receipt_grant] {
        authority
            .provision_scope(
                hub.id(),
                &Scope {
                    actor: foreign_actor.clone(),
                    ticket: None,
                },
                grant,
            )
            .unwrap();
    }
    let signature = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub.id(),device.id(),&coglet,&json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                contract_profile: Default::default(),
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                gateway_origin: None,
                trace_archive: None,
                manage: Default::default(),
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    // Nonexistent validator path is intentional: no Git helper may be invoked.
    let delay_at = Arc::new(AtomicUsize::new(0));
    let delayed = Arc::new(AtomicBool::new(false));
    let clock_delay = delay_at.clone();
    let clock_delayed = delayed.clone();
    let handler = Arc::new(
        DeviceHandler::new(
            config,
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(move || {
                if clock_delay.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    == Ok(1)
                {
                    // Test-local trusted-clock seam, not a production fault flag.
                    std::thread::sleep(Duration::from_millis(1500));
                    clock_delayed.store(true, Ordering::SeqCst);
                }
                Some(10)
            }),
        )
        .unwrap(),
    );
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enroll = json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    let original_files = files(&coglet);
    let bytes = signed_patch(&hub_key, &coglet, &original_files, 1);
    let req = request(&hub_key, &coglet, 2, &bytes);
    let terminal = hub_session
        .patch(req.clone(), &mut bytes.as_slice())
        .await
        .unwrap();
    assert_eq!(terminal["result"]["state"], "applied", "{terminal}");
    assert_eq!(terminal["result"]["step"], 0);
    let poll = json!({"correlation_id":"11".repeat(16),"method":"hub.receipt","target":coglet,"params":{"operation_id":req["correlation_id"]},"context":req["context"],"timeout_ms":10000});
    assert_eq!(
        hub_session.request(poll.clone()).await.unwrap()["result"],
        terminal["result"]
    );
    let mut foreign = poll.clone();
    foreign["correlation_id"] = json!("13".repeat(16));
    foreign["context"]["actor"] = json!(foreign_actor);
    assert_eq!(
        hub_session.request(foreign).await.unwrap()["error"]["code"],
        "not_found"
    );
    let mut unknown = poll.clone();
    unknown["correlation_id"] = json!("12".repeat(16));
    unknown["params"]["operation_id"] = json!("ff".repeat(16));
    assert_eq!(
        hub_session.request(unknown).await.unwrap()["error"]["code"],
        "not_found"
    );
    assert_eq!(
        hub_session
            .patch(req.clone(), &mut bytes.as_slice())
            .await
            .unwrap(),
        terminal
    );
    assert!(handler.share_service(&coglet).is_none());
    assert_eq!(
        std::fs::read_dir(root.path().join("wal")).unwrap().count(),
        0
    );
    let store = PatchStore::new(authority.clone()).unwrap();
    assert_eq!(
        store.staged(&hub.id(), &coglet).unwrap().unwrap().files(),
        &original_files
    );

    // Authentic signed candidates fail the actual executable/provenance/manifest
    // policy without advancing the staged watermark or creating a live runtime.
    for (id, mutation) in [(3, 0), (4, 1), (5, 2), (6, 3), (7, 4)] {
        let mut bad = original_files.clone();
        match mutation {
            0 => {
                bad.insert("bin/step.wasm".into(), hex::encode(b"not Wasm"));
            }
            1 => {
                bad.remove("build/provenance.cbor");
            }
            2 => {
                let raw = hex::decode(&bad["build/provenance.cbor"]).unwrap();
                let mut record = wire::decode(&raw).unwrap();
                record["rewritten_sha256"] = json!("ee".repeat(32));
                bad.insert(
                    "build/provenance.cbor".into(),
                    hex::encode(wire::encode(&record).unwrap()),
                );
            }
            3 => {
                let raw = hex::decode(&bad["manifest.json"]).unwrap();
                let mut manifest: Value = serde_json::from_slice(&raw).unwrap();
                manifest["id"] = json!(format!(
                    "coglet:{}",
                    SecretKey::from_bytes(&[8; 32]).public()
                ));
                bad.insert(
                    "manifest.json".into(),
                    hex::encode(serde_json::to_vec(&manifest).unwrap()),
                );
            }
            _ => {
                // Structurally valid but lacks every required ABI export;
                // keep provenance output binding valid to isolate ABI admission.
                let wasm = b"\0asm\x01\0\0\0";
                bad.insert("bin/step.wasm".into(), hex::encode(wasm));
                let mut record =
                    wire::decode(&hex::decode(&bad["build/provenance.cbor"]).unwrap()).unwrap();
                record["rewritten_sha256"] = json!(hash(wasm));
                bad.insert(
                    "build/provenance.cbor".into(),
                    hex::encode(wire::encode(&record).unwrap()),
                );
            }
        }
        let bad_bytes = signed_patch(&hub_key, &coglet, &bad, 2);
        let rejected = hub_session
            .patch(
                request(&hub_key, &coglet, id, &bad_bytes),
                &mut bad_bytes.as_slice(),
            )
            .await
            .unwrap();
        assert_eq!(rejected["result"]["state"], "failed", "{rejected}");
        assert_eq!(rejected["result"]["error"]["code"], "invalid_argument");
        assert_eq!(
            store
                .staged(&hub.id(), &coglet)
                .unwrap()
                .unwrap()
                .generation(),
            1
        );
    }
    // Delay exactly the SQL admission clock sample, after all guarded transfer
    // and FIN checks. The uncancellable blocking task must refuse late admission
    // after the RPC deadline, while retaining an earlier admitted operation.
    for (id, sample) in [(8, 6), (9, 7)] {
        delayed.store(false, Ordering::SeqCst);
        let late_bytes = signed_patch(&hub_key, &coglet, &original_files, 2);
        let mut late = request(&hub_key, &coglet, id, &late_bytes);
        late["timeout_ms"] = json!(1000);
        delay_at.store(
            late_bytes.len().div_ceil(32768) * 2 + sample,
            Ordering::SeqCst,
        );
        assert!(
            hub_session
                .patch(late.clone(), &mut late_bytes.as_slice())
                .await
                .is_err()
        );
        let late_store = store.clone();
        let late_hub = hub.id();
        let late_target = coglet.clone();
        // SQL readback waits for the actual delayed writer; no sleep/poll oracle.
        tokio::task::spawn_blocking(move || late_store.pending(late_hub, &late_target, 0))
            .await
            .unwrap()
            .unwrap();
        assert!(
            delayed.load(Ordering::SeqCst),
            "admission sample {sample} not delayed"
        );
        assert_eq!(delay_at.load(Ordering::SeqCst), 0);
        assert!(
            store
                .receipt(&PatchOperation::new(hub.id(), &late).unwrap(), || Some(10))
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        store
            .receipt(&PatchOperation::new(hub.id(), &req).unwrap(), || Some(10))
            .unwrap()
            .unwrap(),
        terminal["result"]
    );
    serving_hub.abort();
    serving_device.abort();
    let _ = serving_hub.await;
    let _ = serving_device.await;
    drop(handler);
    drop(store);
    drop(authority);
    let reopened = PatchStore::new(Authority::open(authority_path).unwrap()).unwrap();
    assert_eq!(
        reopened
            .receipt(&PatchOperation::new(hub.id(), &req).unwrap(), || Some(10))
            .unwrap()
            .unwrap(),
        terminal["result"]
    );
    assert_eq!(
        reopened
            .staged(&hub.id(), &coglet)
            .unwrap()
            .unwrap()
            .files(),
        &original_files
    );
    hub.close().await;
    device.close().await;
}
