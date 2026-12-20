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
use coglet_runtime::{ContractProfile, DeviceConfig, DeviceHandler, GatewayOriginPin, TargetPin};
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
fn files(coglet: &str, profile: ContractProfile) -> BTreeMap<String, String> {
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
    let record = json!({"version":"2.0","source_tree":"aa".repeat(32),"recipe_sha256":"bb".repeat(32),"policy_sha256":"cc".repeat(32),"transform_sha256":"dd".repeat(32),"original_sha256":hash(&wasm),"rewritten_sha256":hash(&wasm)});
    let mut manifest = json!({"version":"1.0","id":coglet,"subscriptions":[],"required_capabilities":[],"exclusive_outputs":[],"budgets":{"compute":10000,"compute_mode":compute_mode(),"memory_pages":2,"wall_time_us":2000000,"max_events":16,"host_bytes":65536}});
    if profile == ContractProfile::Surface02 {
        manifest["required_capabilities"] = json!(["softmax.app.read"]);
    }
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
fn config(
    root: &Path,
    hub: &Endpoint,
    device: &Endpoint,
    coglet: &str,
    profile: ContractProfile,
) -> DeviceConfig {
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
        catalog: if profile == ContractProfile::Surface02 {
            json!([{ "events":[],"reads":["softmax.app.read"],"actions":[],"exclusive":[] }])
        } else {
            json!([])
        },
        grants: json!({"coglet":coglet,"operations":if profile == ContractProfile::Surface02 { vec!["softmax.app.read"] } else { vec![] },"resources":[]}),
        kill_switch: {
            let path = root.join("kill-switch.json");
            std::fs::write(&path, br#"{"latched":false}"#).unwrap();
            Some(path)
        },
        targets: BTreeMap::from([(
            coglet.to_owned(),
            TargetPin {
                contract_profile: profile,
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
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
    patch_install_status_successor_reopen_and_start(
        false,
        ContractProfile::Surface01,
        false,
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_patch_install_original_signed_aliases_and_canonical_grants_reopen() {
    patch_install_status_successor_reopen_and_start(true, ContractProfile::Surface01, false, false)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_surface02_patch_install_successor_reopen_and_native_step() {
    patch_install_status_successor_reopen_and_start(
        false,
        ContractProfile::Surface02,
        false,
        false,
    )
    .await;
}

// Public synthetic prerequisite only: no private input, provider or daemon proof.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_surface02_gateway_origin_patch_install_reopen_and_native_step() {
    patch_install_status_successor_reopen_and_start(false, ContractProfile::Surface02, true, false)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_catalog_production_patch_install_recovery_and_native_start() {
    patch_install_status_successor_reopen_and_start(false, ContractProfile::Surface02, false, true)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_catalog_set_production_install_recovery_and_native_step() {
    catalog_install_flow(false, ContractProfile::Surface02, false, 2).await;
}

async fn patch_install_status_successor_reopen_and_start(
    aliases: bool,
    profile: ContractProfile,
    gateway_origin: bool,
    with_catalog: bool,
) {
    catalog_install_flow(aliases, profile, gateway_origin, usize::from(with_catalog)).await;
}

async fn catalog_install_flow(
    aliases: bool,
    profile: ContractProfile,
    gateway_origin: bool,
    with_catalog: usize,
) {
    let root = tempfile::tempdir().unwrap();
    // Distinct fixture endpoint identities keep the process-wide scheduler isolated.
    let identity = if gateway_origin {
        32
    } else if with_catalog != 0 {
        42 + with_catalog as u8
    } else if profile == ContractProfile::Surface02 {
        22
    } else if aliases {
        12
    } else {
        2
    };
    let hub_key = SecretKey::from_bytes(&[identity; 32]);
    let device_key = SecretKey::from_bytes(&[identity + 2; 32]);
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

    let root_files = files(&coglet, profile);
    // Mirror the installed setup from the exact signed bytes, including every
    // auxiliary /code file. Derive real pins via the public API, not constants.
    let origin = gateway_origin.then(|| {
        assert_eq!(profile, ContractProfile::Surface02);
        let initial_files: BTreeMap<_, _> = root_files
            .iter()
            .map(|(path, bytes)| (format!("/code/{path}"), bytes.clone()))
            .collect();
        let manifest: Value =
            serde_json::from_slice(&hex::decode(&root_files["manifest.json"]).unwrap()).unwrap();
        let setup = json!({
            "contract_profile":profile,
            "manifest":manifest,
            "initial_files":initial_files,
            "initial_effect_ids":{"actions":[],"timers":[],"llm_requests":[]},
            "initial_llm_requests":[],"initial_inbox_wakes":[],
            "initial_timers":[],"initial_actions":[]
        });
        let pin = GatewayOriginPin::from_setup(&setup, "11".repeat(16)).unwrap();
        assert_eq!(pin.contract_profile, ContractProfile::Surface02);
        pin
    });
    let configured = || {
        let mut configured = config(root.path(), &hub, &device, &coglet, profile);
        let target = configured.targets.get_mut(&coglet).unwrap();
        target.gateway_origin = origin.clone();
        if with_catalog != 0 {
            let raw = include_str!("../../examples/trusted-extension-catalog.json");
            target.trusted_extension_catalog = Some(coglet_runtime::TrustedExtensionCatalogPin {
                json: raw.into(),
                sha256: hash(raw.as_bytes()),
                additional: Vec::new(),
            });
            if with_catalog == 2 {
                let second = raw.replace("game", "feature");
                target.trusted_extension_catalogs = Some(vec![
                    target.trusted_extension_catalog.take().unwrap(),
                    coglet_runtime::TrustedExtensionCatalogPin {
                        sha256: hash(second.as_bytes()),
                        json: second,
                        additional: Vec::new(),
                    },
                ]);
            }
        }
        configured
    };
    let first = handler(configured(), &authority, root.path());
    if gateway_origin && !cfg!(feature = "native-engine") {
        assert_eq!(
            first.err().expect("native-free origin must refuse"),
            "gateway origin requires native-engine support"
        );
        assert_eq!(
            std::fs::read_dir(root.path().join("wal")).unwrap().count(),
            0
        );
        hub.close().await;
        device.close().await;
        return;
    }
    let first = first.unwrap();
    let mut serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(first.clone()));
    let enroll = json!({"correlation_id":"01".repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );

    // Preinstall: stage a complete root tree at generation 5. No WAL exists.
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
                    invocation: std::sync::Arc::new(()),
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
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    {
        let service = first.share_service(&coglet).unwrap();
        let locked = service.lock().unwrap();
        assert_eq!(locked.gateway_origin(), origin.as_ref());
        assert_eq!(locked.contract_profile(), profile);
    }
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

    // Installed successor patch: unrestricted targets apply it and replay it
    // on reopen; the fixed-origin target must refuse even an auxiliary change.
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
    let (expected_tree, expected_generation) = if gateway_origin {
        // fence_new_code refuses the immutable origin before patch admission;
        // PatchStore::admit maps this pre-credit fence refusal to conflict.
        assert_eq!(applied["error"]["code"], "conflict", "{applied}");
        (tree.clone(), 5)
    } else {
        assert_eq!(applied["result"]["state"], "applied", "{applied}");
        (next_tree, 6)
    };
    let status = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x27, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["live_tree"], expected_tree, "{status}");
    assert_eq!(status["result"]["generation"], expected_generation);

    // Restart: no live handler/service. Same SQL authority and private WAL.
    serving_hub.abort();
    serving_device.abort();
    let _ = (&mut serving_hub).await;
    let _ = serving_device.await;
    drop(first);
    if with_catalog == 2 {
        let wal = root
            .path()
            .join("wal")
            .join(hash(coglet.as_bytes()))
            .join("state.wal");
        let mut retired = false;
        for _ in 0..100 {
            match coglet_runtime::DurableStore::open_completed(&wal) {
                Ok(store) => {
                    drop(store);
                    retired = true;
                    break;
                }
                Err(e) if e.starts_with("WAL already owned:") => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => panic!("unexpected retirement failure: {e}"),
            }
        }
        assert!(retired, "original WAL owner must retire");
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&wal)
            .unwrap()
            .write_all(&[0, 1])
            .unwrap();
        let before = std::fs::read(&wal).unwrap();
        for mutation in 0..6 {
            let mut changed = configured();
            let target = changed.targets.get_mut(&coglet).unwrap();
            match mutation {
                0 => target
                    .trusted_extension_catalogs
                    .as_mut()
                    .unwrap()
                    .reverse(),
                1 => {
                    target.trusted_extension_catalogs.as_mut().unwrap().pop();
                }
                2 => {
                    let pin = &mut target.trusted_extension_catalogs.as_mut().unwrap()[1];
                    pin.json.push(' ');
                    pin.sha256 = hash(pin.json.as_bytes());
                }
                3 => target.contract_profile = ContractProfile::Surface01,
                4 => target.trusted_extension_catalogs = None,
                5 => {
                    let raw = include_str!("../../examples/trusted-extension-catalog.json")
                        .replace("game", "extra");
                    target.trusted_extension_catalogs.as_mut().unwrap().push(
                        coglet_runtime::TrustedExtensionCatalogPin {
                            sha256: hash(raw.as_bytes()),
                            json: raw,
                            additional: Vec::new(),
                        },
                    );
                }
                _ => unreachable!(),
            }
            // Refusal-only admission must not start background recovery. A
            // normal constructor's driver can retain Inner after h is dropped,
            // racing the NEXT mutation for the same original WAL. This trusted
            // local constructor uses identical pins/locks and recover_running,
            // but has no detached writer; it is never served or started here.
            let error = match DeviceHandler::new_for_work_recovery(
                changed,
                authority.clone(),
                root.path().join("no-git-validator"),
                Arc::new(|| Some(10)),
            ) {
                Err(e) => e,
                Ok(h) => {
                    let error = tokio::time::timeout(Duration::from_secs(5), h.recover_running())
                        .await
                        .expect("bounded mutation recovery")
                        .expect_err("changed source must refuse");
                    drop(h);
                    error
                }
            };
            assert_eq!(
                error, "installed target catalog set mismatch",
                "mutation {mutation}"
            );
            // A strict open must acquire custody and see the still-torn tail,
            // never another mutation's writer. It cannot repair the WAL.
            assert_eq!(
                coglet_runtime::DurableStore::open_completed(&wal)
                    .err()
                    .expect("torn original WAL"),
                "incomplete historical WAL",
                "mutation {mutation} retired before next admission"
            );
            assert_eq!(std::fs::read(&wal).unwrap(), before, "mutation {mutation}");
        }
    }
    let mut second = None;
    for _ in 0..100 {
        match handler(configured(), &authority, root.path()) {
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
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(second.clone()));
    let status = hub_session
        .request(lifecycle(&hub_key, &coglet, 0x28, "hub.status", json!({})))
        .await
        .unwrap();
    assert_eq!(status["result"]["live_tree"], expected_tree, "{status}");
    assert_eq!(status["result"]["generation"], expected_generation);
    // Same original receipt after reopen; a retry does not run a second cut.
    assert_eq!(
        hub_session.request(install.clone()).await.unwrap()["result"],
        installed["result"]
    );
    // Start replays the root plus any permitted successor (no Git validator),
    // then needs the native schedule. Unrestricted default builds refuse start;
    // native runs at gen 6, or the immutable origin's unchanged gen 5.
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
        assert_eq!(status["result"]["live_tree"], expected_tree);
        // Running restart admission replays the installed patch history (no
        // Git validator), re-verifies local policy and keeps the coglet running.
        serving_hub.abort();
        serving_device.abort();
        let _ = serving_hub.await;
        let _ = serving_device.await;
        drop(second);
        let mut third = None;
        for _ in 0..100 {
            match handler(configured(), &authority, root.path()) {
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
        assert_eq!(status["result"]["live_tree"], expected_tree);
        assert_eq!(status["result"]["generation"], expected_generation);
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
            assert_eq!(locked.gateway_origin(), origin.as_ref());
            assert_eq!(locked.contract_profile(), profile);
            assert_eq!(record["status"], "committed", "{record}");
            if let Some(pin) = &origin {
                assert_eq!(record["trace_id"], pin.trace_id);
                assert_eq!(record["coglet"], pin.coglet);
                assert_eq!(record["manifest_hash"], pin.manifest_hash);
                assert_eq!(record["code_hash"], pin.code_hash);
            }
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
            match handler(configured(), &authority, root.path()) {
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
        {
            let locked = recovered.lock().unwrap();
            assert_eq!(locked.gateway_origin(), origin.as_ref());
            assert_eq!(locked.contract_profile(), profile);
            assert_eq!(locked.records().last(), Some(&journal));
        }
        if with_catalog != 0 {
            let wal_path = root
                .path()
                .join("wal")
                .join(hash(coglet.as_bytes()))
                .join("state.wal");
            // Inspect a copy of the quiescent WAL while the recovered
            // coordinator retains its exclusive lock on the original.
            let snapshot = root.path().join("catalog-check.wal");
            std::fs::copy(wal_path, &snapshot).unwrap();
            let wal = coglet_runtime::DurableStore::open(&snapshot).unwrap();
            let raw = include_str!("../../examples/trusted-extension-catalog.json");
            if with_catalog == 2 {
                let pins = configured().targets[&coglet]
                    .trusted_extension_catalogs
                    .clone()
                    .unwrap();
                assert_eq!(
                    wal.state().unwrap()["managed"]["identity"]["config"]["trusted_extension_catalogs"],
                    json!({"profile":profile,"pins":[pins[0].sha256,pins[1].sha256]})
                );
                assert_ne!(wal.state().unwrap()["catalog_pin"], hash(raw.as_bytes()));
            } else {
                assert_eq!(wal.state().unwrap()["catalog_pin"], hash(raw.as_bytes()));
            }
        }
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
