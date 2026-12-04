//! Actual encrypted iroh `manage.patch` preinstall -> `hub.install` -> status ->
//! successor patch -> reopen/recovery -> start, through production DeviceHandler.
//! The installed code is consumed from the retained original patch operation:
//! no seeded install, Git helper, signed ref or accepted-ref archive is used.
//! The default build cannot start (no native schedule, no mock fallback), so the
//! start step asserts refusal there and a running coordinator under native-engine.
#![cfg(feature = "device")]
use coglet_proto::{
    authority::{Authority, Grant, Scope, patches::PatchStore},
    manage_patch::{Patch, code_tree_hash},
    signing,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use coglet_runtime::{DeviceConfig, DeviceHandler, TargetPin};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, future::Future, path::Path, pin::Pin, sync::Arc, time::Duration};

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
fn compute_mode() -> String {
    #[cfg(feature = "native-engine")]
    return coglet_engine_wamr::COMPUTE_MODE.into();
    #[cfg(not(feature = "native-engine"))]
    "fixture.interpreter".into()
}
fn files(coglet: &str) -> BTreeMap<String, String> {
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
    let manifest = json!({"version":"1.0","id":coglet,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":compute_mode(),"memory_pages":2,"wall_time_us":2000000,"max_events":16,"host_bytes":65536}});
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
        ("payload".into(), hex::encode(vec![8; 4096])),
    ])
}
fn signed_patch(
    key: &SecretKey,
    coglet: &str,
    base: Option<&str>,
    changes: &BTreeMap<String, String>,
    revision: &str,
    generation: u64,
) -> Vec<u8> {
    let changes: Vec<_> = changes
        .iter()
        .map(|(path, bytes)| json!({"path":path,"bytes":bytes}))
        .collect();
    let mut value = json!({"revision":revision,"generation":generation,"files":changes,"signature":"00".repeat(64)});
    if let Some(base) = base {
        value["base"] = json!(base);
    }
    let patch = Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(&patch.preimage(&key.public().to_string(), coglet).unwrap())
            .to_bytes()
    ));
    wire::encode(&value).unwrap()
}
fn patch_request(hub: &SecretKey, coglet: &str, id: u8, bytes: &[u8]) -> Value {
    json!({"correlation_id":format!("{id:02x}").repeat(16),"method":"manage.patch","target":coglet,"params":{"size":bytes.len(),"sha256":hash(bytes)},"context":{"actor":format!("hub:{}",hub.public())},"timeout_ms":10000})
}
fn lifecycle(hub: &SecretKey, coglet: &str, id: u8, method: &str, params: Value) -> Value {
    json!({"correlation_id":format!("{id:02x}").repeat(16),"method":method,"target":coglet,"params":params,"context":{"actor":format!("hub:{}",hub.public())},"timeout_ms":10000})
}
fn config(root: &Path, hub: &Endpoint, device: &Endpoint, coglet: &str) -> DeviceConfig {
    #[cfg(feature = "native-engine")]
    let native_schedule = Some(
        json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}),
    );
    #[cfg(not(feature = "native-engine"))]
    let native_schedule: Option<Value> = None;
    DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: root.join("wal"),
        quarantine: root.join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: {
            let path = root.join("kill-switch.json");
            std::fs::write(&path, br#"{"latched":false}"#).unwrap();
            Some(path)
        },
        targets: BTreeMap::from([(
            coglet.to_owned(),
            TargetPin {
                trusted_extension_catalog: None,
                gateway_origin: None,
                trace_archive: None,
                manage: Default::default(),
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule,
            },
        )]),
        adapter: None,
        profile: None,
    }
}
fn handler(
    config: DeviceConfig,
    authority: &Authority,
    root: &Path,
) -> Result<Arc<DeviceHandler>, String> {
    DeviceHandler::new(
        config,
        authority.clone(),
        root.join("no-git-validator"),
        Arc::new(|| Some(10)),
    )
    .map(Arc::new)
    .map_err(|e| e.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_patch_install_status_successor_reopen_and_start() {
    patch_install_status_successor_reopen_and_start(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_patch_install_original_signed_aliases_and_canonical_grants_reopen() {
    patch_install_status_successor_reopen_and_start(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_catalog_production_patch_install_recovery_and_native_start() {
    patch_install_status_successor_reopen_and_start(false, true).await;
}

async fn patch_install_status_successor_reopen_and_start(aliases: bool, with_catalog: bool) {
    let config = |root: &Path, hub: &Endpoint, device: &Endpoint, coglet: &str| {
        let mut config = config(root, hub, device, coglet);
        if with_catalog {
            let raw = include_str!("../examples/trusted-extension-catalog.json");
            config
                .targets
                .get_mut(coglet)
                .unwrap()
                .trusted_extension_catalog = Some(coglet_runtime::TrustedExtensionCatalogPin {
                contract_profile: coglet_runtime::ContractProfile::Surface02,
                json: raw.into(),
                sha256: hash(raw.as_bytes()),
            });
        }
        config
    };
    let root = tempfile::tempdir().unwrap();
    // Each concurrent scenario needs distinct peer identities: the production
    // scheduler intentionally shares admission budgets across equal peer pairs.
    let variant = if with_catalog {
        10
    } else if aliases {
        20
    } else {
        0
    };
    let hub_key = SecretKey::from_bytes(&[2 + variant; 32]);
    let device_key = SecretKey::from_bytes(&[4 + variant; 32]);
    let coglet_key = SecretKey::from_bytes(&[3 + variant; 32]);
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
    // Both encrypted peers are local fixtures. Do not depend on unsigned test
    // binaries receiving LAN UDP through macOS application-firewall policy.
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
    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let methods = [
        "hub.install",
        "hub.start",
        "hub.status",
        "hub.receipt",
        "manage.patch",
        "manage.pause",
        "manage.step",
    ];
    let grants: Vec<Grant> = methods
        .iter()
        .map(|m| Grant {
            method: (*m).into(),
            target: Some(coglet.clone()),
            expires: 1000,
            generation: 7,
        })
        .collect();
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    let actor = Scope {
        actor: format!("hub:{}", hub.id()),
        ticket: None,
    };
    for grant in &grants {
        authority.provision_scope(hub.id(), &actor, grant).unwrap();
    }
    let signed_methods: Vec<_> = methods
        .iter()
        .map(|method| match (*method, aliases) {
            ("manage.pause", true) => "debug.pause",
            ("manage.step", true) => "debug.step",
            (method, _) => method,
        })
        .collect();
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":signed_methods});
    let signature = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
    let delegation = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(signature.to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &delegation, || Some(10))
        .unwrap();

    let first = handler(
        config(root.path(), &hub, &device, &coglet),
        &authority,
        root.path(),
    )
    .unwrap();
    let mut serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(first.clone()));
    let enroll = json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );

    // Preinstall: stage a complete root tree at generation 5. No WAL exists.
    let root_files = files(&coglet);
    let tree = code_tree_hash(&root_files).unwrap();
    let all: BTreeMap<_, _> = root_files.clone();
    let bytes = signed_patch(&hub_key, &coglet, None, &all, &tree, 5);
    let preinstall = patch_request(&hub_key, &coglet, 0x20, &bytes);
    let staged = hub_session
        .patch(preinstall.clone(), &mut bytes.as_slice())
        .await
        .unwrap();
    assert_eq!(staged["result"]["state"], "applied", "{staged}");
    assert_eq!(
        std::fs::read_dir(root.path().join("wal")).unwrap().count(),
        0
    );
    assert!(first.share_service(&coglet).is_none());

    // Refusals consume no authority: a non-staged tree, the legacy ref-shaped
    // initial, and an install ID that collides with the original patch ID.
    let bogus = hex::encode([0x42; 32]);
    let denied = hub_session
        .request(lifecycle(
            &hub_key,
            &coglet,
            0x21,
            "hub.install",
            json!({"delegation":delegation,"initial":bogus}),
        ))
        .await
        .unwrap();
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    let collide = hub_session
        .request(lifecycle(
            &hub_key,
            &coglet,
            0x20,
            "hub.install",
            json!({"delegation":delegation,"initial":tree}),
        ))
        .await
        .unwrap();
    assert!(collide.get("error").is_some(), "{collide}");
    let legacy = hub_session
        .request(lifecycle(
            &hub_key,
            &coglet,
            0x22,
            "hub.install",
            json!({"delegation":delegation,"initial":{"statement":{}}}),
        ))
        .await;
    // The current transport schema rejects the old signed-ref shape before send.
    assert!(legacy.is_err(), "{legacy:?}");
    assert_eq!(
        std::fs::read_dir(root.path().join("wal")).unwrap().count(),
        0
    );

    // The applied root is not a capability: an expired current install scope
    // must refuse before any private WAL, even though staging stays applied.
    let install_grant = grants.iter().find(|g| g.method == "hub.install").unwrap();
    let mut expired = install_grant.clone();
    expired.expires = 10;
    let expired_scope = Scope {
        actor: actor.actor.clone(),
        ticket: Some("ef".repeat(16)),
    };
    authority
        .provision_scope(hub.id(), &expired_scope, &expired)
        .unwrap();
    let mut expired_request = lifecycle(
        &hub_key,
        &coglet,
        0x1f,
        "hub.install",
        json!({"delegation":delegation,"initial":tree}),
    );
    expired_request["context"]["ticket"] = json!(expired_scope.ticket);
    let no_authority = hub_session.request(expired_request).await.unwrap();
    assert_eq!(
        no_authority["error"]["code"], "permission_denied",
        "{no_authority}"
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("wal")).unwrap().count(),
        0
    );

    // Real install consumes the exact staged operation.
    let install = lifecycle(
        &hub_key,
        &coglet,
        0x23,
        "hub.install",
        json!({"delegation":delegation,"initial":tree}),
    );
    if aliases {
        let mut forged = install.clone();
        forged["params"]["delegation"]["statement"]["methods"] = json!(methods);
        assert!(
            hub_session.request(forged.clone()).await.is_err(),
            "sender must not canonicalize signed proof in place"
        );
        // Bypass Session's outgoing validation to exercise the production
        // receiver independently; forged proof must not create private state.
        let denied = first
            .handle(
                RequestContext {
                    peer: hub.id(),
                    local: device.id(),
                    deadline: tokio::time::Instant::now() + Duration::from_secs(10),
                },
                forged,
            )
            .await;
        assert_eq!(denied["error"]["code"], "invalid_argument", "{denied}");
        assert_eq!(
            std::fs::read_dir(root.path().join("wal")).unwrap().count(),
            0
        );
    }
    let installed = hub_session.request(install.clone()).await.unwrap();
    if with_catalog {
        assert_eq!(
            first
                .share_service(&coglet)
                .unwrap()
                .lock()
                .unwrap()
                .contract_profile(),
            coglet_runtime::ContractProfile::Surface02
        );
    }
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    assert_eq!(
        first
            .share_service(&coglet)
            .unwrap()
            .lock()
            .unwrap()
            .managed_identity()
            .unwrap()["delegation"],
        delegation,
        "install retains ORIGINAL signed bytes, never the validation projection"
    );
    assert_eq!(
        installed["result"]["operation_id"],
        install["correlation_id"]
    );
    assert_eq!(
        hub_session.request(install.clone()).await.unwrap()["result"],
        installed["result"]
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("wal")).unwrap().count(),
        1
    );
    let status = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x24, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["state"], "stopped", "{status}");
    assert_eq!(status["result"]["live_tree"], tree);
    assert_eq!(status["result"]["generation"], 5);
    assert!(status["result"].get("live_commit").is_none());
    // Original patch and install receipts remain separate, original-ID receipts.
    let receipt = |id: &Value| {
        let mut r = lifecycle(
            &hub_key,
            &coglet,
            0x25,
            "hub.receipt",
            json!({"operation_id":id}),
        );
        r["correlation_id"] = json!(hash(id.to_string().as_bytes())[..32].to_owned());
        r
    };
    assert_eq!(
        hub_session
            .request(receipt(&preinstall["correlation_id"]))
            .await
            .unwrap()["result"],
        staged["result"]
    );
    assert_eq!(
        hub_session
            .request(receipt(&install["correlation_id"]))
            .await
            .unwrap()["result"],
        installed["result"]
    );

    // Installed successor patch: signed from the live tree, replayed on reopen.
    let live = coglet.clone();
    let mut changed = root_files.clone();
    changed.insert("payload".into(), hex::encode(vec![9; 4096]));
    let next_tree = code_tree_hash(&changed).unwrap();
    let delta = BTreeMap::from([("payload".to_owned(), changed["payload"].clone())]);
    let next = signed_patch(&hub_key, &live, Some(&tree), &delta, &next_tree, 6);
    let applied = hub_session
        .patch(
            patch_request(&hub_key, &live, 0x26, &next),
            &mut next.as_slice(),
        )
        .await
        .unwrap();
    assert_eq!(applied["result"]["state"], "applied", "{applied}");
    let status = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x27, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["live_tree"], next_tree, "{status}");
    assert_eq!(status["result"]["generation"], 6);

    // Restart: no live handler/service. Same SQL authority and private WAL.
    serving_hub.abort();
    serving_device.abort();
    let _ = (&mut serving_hub).await;
    let _ = serving_device.await;
    drop(first);
    let mut second = None;
    for _ in 0..100 {
        match handler(
            config(root.path(), &hub, &device, &coglet),
            &authority,
            root.path(),
        ) {
            Ok(h) => {
                second = Some(h);
                break;
            }
            Err(error) if error.starts_with("WAL already owned:") => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => panic!("unexpected handler reopen failure: {error}"),
        }
    }
    let second = second.expect("reopened DeviceHandler");
    second.recover_running().await.unwrap();
    if with_catalog {
        assert_eq!(
            second
                .share_service(&coglet)
                .unwrap()
                .lock()
                .unwrap()
                .contract_profile(),
            coglet_runtime::ContractProfile::Surface02
        );
    }
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(second.clone()));
    let status = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x28, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["live_tree"], next_tree, "{status}");
    assert_eq!(status["result"]["generation"], 6);
    // Same original receipt after reopen; a retry does not run a second cut.
    assert_eq!(
        hub_session.request(install.clone()).await.unwrap()["result"],
        installed["result"]
    );
    // Start replays root + successor patch (no Git validator exists), then needs
    // the native schedule. Default build: refused. Native: running at gen 6.
    // Staged retention is untouched by installed activity.
    let store = PatchStore::new(authority.clone()).unwrap();
    assert_eq!(
        store.staged(&hub.id(), &coglet).unwrap().unwrap().files(),
        &root_files
    );
    let started = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x29, "hub.start", json!({})))
        .await
        .unwrap();
    if cfg!(feature = "native-engine") {
        assert_eq!(started["result"]["state"], "applied", "{started}");
        let status = hub_session
            .request(lifecycle(&hub_key, &coglet, 0x2a, "hub.status", json!({})))
            .await
            .unwrap();
        assert_eq!(status["result"]["state"], "running", "{status}");
        assert_eq!(status["result"]["live_tree"], next_tree);
        // Running restart admission replays root+successor patches again (no
        // Git validator), re-verifies local policy and keeps the coglet running.
        serving_hub.abort();
        serving_device.abort();
        let _ = serving_hub.await;
        let _ = serving_device.await;
        drop(second);
        let mut third = None;
        for _ in 0..100 {
            match handler(
                config(root.path(), &hub, &device, &coglet),
                &authority,
                root.path(),
            ) {
                Ok(h) => {
                    third = Some(h);
                    break;
                }
                Err(error) if error.starts_with("WAL already owned:") => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => panic!("unexpected handler reopen failure: {error}"),
            }
        }
        let third = third.expect("third DeviceHandler");
        third.recover_running().await.unwrap();
        let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
        let serving_device = tokio::spawn(device_session.clone().serve(third.clone()));
        let status = hub_session
            .request(lifecycle(&hub_key, &coglet, 0x2b, "hub.status", json!({})))
            .await
            .unwrap();
        assert_eq!(status["result"]["state"], "running", "{status}");
        assert_eq!(status["result"]["live_tree"], next_tree);
        assert_eq!(status["result"]["generation"], 6);
        // `running` alone proves admission, not a handle invocation. Drive an
        // actual synthetic manage-step AFTER running recovery and read back its
        // committed native journal, code pin and measured compute.
        let paused = hub_session
            .request(lifecycle(
                &hub_key,
                &coglet,
                0x2c,
                "manage.pause",
                json!({}),
            ))
            .await
            .unwrap();
        assert_eq!(paused["result"]["state"], "applied", "{paused}");
        let stepped = hub_session
            .request(lifecycle(&hub_key, &coglet, 0x2d, "manage.step", json!({})))
            .await
            .unwrap();
        assert!(stepped.get("error").is_none(), "{stepped}");
        let service = third.share_service(&coglet).unwrap();
        let journal = {
            let locked = service.lock().unwrap();
            let record = locked.records().last().expect("native step journal");
            assert_eq!(record["status"], "committed", "{record}");
            assert_eq!(record["engine"]["policy"], compute_mode());
            assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
            assert_eq!(
                record["code_hash"],
                hash(&hex::decode(&root_files["bin/step.wasm"]).unwrap())
            );
            assert_eq!(record["events"][0]["kind"], "runtime.manage_step");
            record.clone()
        };
        assert_eq!(journal["events"][0]["correlation_id"], "2d".repeat(16));
        drop(service);
        serving_hub.abort();
        serving_device.abort();
        let _ = serving_hub.await;
        let _ = serving_device.await;
        drop(third);
        let mut fourth = None;
        for _ in 0..100 {
            match handler(
                config(root.path(), &hub, &device, &coglet),
                &authority,
                root.path(),
            ) {
                Ok(h) => {
                    fourth = Some(h);
                    break;
                }
                Err(error) if error.starts_with("WAL already owned:") => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => panic!("unexpected post-step reopen failure: {error}"),
            }
        }
        let fourth = fourth.expect("post-native-step DeviceHandler");
        fourth.recover_running().await.unwrap();
        let recovered = fourth.share_service(&coglet).unwrap();
        assert_eq!(recovered.lock().unwrap().records().last(), Some(&journal));
        hub.close().await;
        device.close().await;
        return;
    } else {
        assert!(started.get("error").is_some(), "{started}");
    }
    serving_hub.abort();
    serving_device.abort();
    let _ = serving_hub.await;
    let _ = serving_device.await;
    hub.close().await;
    device.close().await;
}
