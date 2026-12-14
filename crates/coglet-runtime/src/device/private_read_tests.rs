//! ADR-0038 receiver-side private reads over the ACTUAL encrypted iroh
//! `Session -> DeviceHandler -> Authority -> runtime WAL` path. Heard bytes and
//! their epoch provenance come from SurfaceSession event/read-reply ingress;
//! genuine receiver ACK/commit/reversal preserve offline archives while refusing
//! inherited and mixed history. Lifecycle installs are local fixtures, guest
//! steps use MockEngine; router saga acceptance belongs to separate hub tests.
//! This test does not qualify native/acoustic playback or lease migration.
use super::*;
use coglet_proto::{
    private_ownership::{Preparation, Terms},
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::time::Duration;
include!("../private_heard_archive_test_support.rs");

// Cold receiver recovery authenticates the original install, independently of
// the delegated manage methods exercised by these synthetic fixtures.
fn signed_install_identity(hub: &iroh::SecretKey, target: &str, delegation: Value) -> Value {
    let statement = json!({"purpose":"hub-ref","hub":hub.public().to_string(),
        "coglet":target,"ref":"refs/heads/hub","old":null,"new":"a".repeat(40),
        "archive_sha256":"0".repeat(64),"generation":1});
    let signature = hex::encode(
        hub.sign(&signing::preimage("hub-ref", &statement).unwrap())
            .to_bytes(),
    );
    json!({"live_commit":"a".repeat(40),"delegation":delegation,
        "initial":{"signer":hub.public().to_string(),"statement":statement,"signature":signature}})
}

struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}

fn read(target: &str, path: &str, actor: &str, id: u64) -> Value {
    json!({"method":"manage.read","target":target,"correlation_id":format!("{id:032x}"),
        "params":{"path":path,"offset":0,"limit":4096},
        "context":{"actor":actor},"timeout_ms":10000})
}

fn code(reply: &Value) -> &str {
    reply["error"]["code"].as_str().unwrap_or("")
}

/// A refusal carries no result, text or ownership detail of any kind.
fn assert_bare_denial(reply: &Value) {
    assert_eq!(code(reply), "permission_denied", "{reply}");
    assert!(reply.get("result").is_none(), "{reply}");
    let text = reply.to_string();
    for leak in ["hello", "epoch", "owner", "surface:", "speech."] {
        assert!(!text.contains(leak), "refusal leaked {leak}: {text}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_read_receiver_authenticated_owner_slice() {
    archive_receiver_trace(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_action_error_unclassified_custody_refuses_owner_and_foreign() {
    // Same producer without the unclassified terminal is an owner-positive;
    // adding real action/error content must conservatively refuse whole export.
    archive_receiver_trace(false).await;
    archive_receiver_trace(true).await;
}
async fn archive_receiver_trace(private_error: bool) {
    let root = tempfile::tempdir().unwrap();
    // Libtest runs both archive traces concurrently. The transport scheduler
    // is process-wide by (local, peer); unrelated fixtures must not share IDs.
    static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let fixture = NEXT_FIXTURE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let key = |role: &str| {
        use sha2::{Digest, Sha256};
        SecretKey::from_bytes(
            &Sha256::digest(format!("private-read-slice:{fixture}:{role}")).into(),
        )
    };
    let (hub_key, device_key) = (key("hub"), key("device"));
    let coglet_key = SecretKey::from_bytes(&[10; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let owner = format!("hub:{}", hub_key.public());
    let actor_of = |n: u8| format!("hub:{}", SecretKey::from_bytes(&[n; 32]).public());
    let (revoked, granted_unbound, ungranted) = (actor_of(21), actor_of(22), actor_of(23));

    let endpoint = |secret: SecretKey, alpn: bool| async move {
        let builder = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
            .secret_key(secret);
        if alpn {
            builder.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
        } else {
            builder.bind().await.unwrap()
        }
    };
    let hub = endpoint(hub_key.clone(), true).await;
    let device = endpoint(device_key.clone(), false).await;
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_session = Session::with_clock(
        accepted.await.unwrap(),
        hub.id(),
        Role::Hub,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let device_session =
        Session::with_clock(connection, device.id(), Role::Device, Arc::new(|| Some(10))).unwrap();

    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let other = format!("coglet:{}", SecretKey::from_bytes(&[11; 32]).public());
    let mut grants = vec![Grant {
        method: "manage.read".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    }];
    grants.push(Grant {
        target: Some(other.clone()),
        ..grants[0].clone()
    });
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    for actor in [&owner, &revoked, &granted_unbound] {
        authority
            .provision_scope(
                hub.id(),
                &Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                &grants[0],
            )
            .unwrap();
    }
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["manage.read"]});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &proof, || Some(10))
        .unwrap();

    let wal_root = root.path().join("wal");
    let wal = wal_root.join(digest(coglet.as_bytes())).join("state.wal");
    create_private_dir(wal.parent().unwrap()).unwrap();
    let delegation = proof.clone();
    let setup = archive_setup(&coglet);
    let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
    service
        .managed_install(
            &signed_install_identity(&hub_key, &coglet, delegation),
            &"f".repeat(32),
        )
        .unwrap();
    service.managed_start().unwrap();
    let source = archive_source();
    service
        .private_provision_owner(
            &source,
            vec!["speech.position".into(), "speech.start".into()],
            Default::default(),
        )
        .unwrap();
    let service = Arc::new(std::sync::Mutex::new(service));
    let step = append_archive_turn_with_error(service.clone(), &coglet, 3, 1, "4", private_error);
    drop(service);

    // Same runtime, separately installed target: no private history is copied.
    let other_key = SecretKey::from_bytes(&[11; 32]);
    let other_statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":other,"generation":9,"expires":1000,"methods":["manage.read"]});
    let other_proof = json!({"statement":other_statement,"signer":other_key.public().to_string(),"signature":hex::encode(other_key.sign(&signing::preimage("delegation",&other_statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &other, &other_proof, || Some(10))
        .unwrap();
    let other_grant = Grant {
        target: Some(other.clone()),
        ..grants[0].clone()
    };
    authority
        .provision_scope(
            hub.id(),
            &Scope {
                actor: owner.clone(),
                ticket: None,
            },
            &other_grant,
        )
        .unwrap();
    let other_wal = wal_root.join(digest(other.as_bytes())).join("state.wal");
    create_private_dir(other_wal.parent().unwrap()).unwrap();
    let mut service = RuntimeService::open(&other_wal, &archive_setup(&other), 128).unwrap();
    service
        .managed_install(
            &signed_install_identity(&hub_key, &other, other_proof),
            &"e".repeat(32),
        )
        .unwrap();
    service.managed_start().unwrap();
    service.private_provision_observer(&source, 1).unwrap();
    drop(service);

    let path = format!("@step/{step}");
    let mut config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: wal_root.clone(),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                contract_profile: Default::default(),
                gateway_origin: None,
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec![
                        "@step/".into(),
                        crate::heard::PATH.into(),
                        "/data/".into(),
                        "/logs/".into(),
                    ],
                    write_paths: vec![],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    config
        .targets
        .insert(other.clone(), config.targets[&coglet].clone());
    let handler = Arc::new(
        DeviceHandler::new(
            config.clone(),
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );

    // 1. Authority-granted but not bound to the private owner: bare refusal,
    //    the same as an ungranted actor, and the owner exact epoch is untouched.
    for (n, actor) in [(1, &granted_unbound), (2, &revoked), (3, &ungranted)] {
        let reply = hub_session
            .request(read(&coglet, &path, actor, n))
            .await
            .unwrap();
        assert_bare_denial(&reply);
    }
    // 2. Trusted-local binding makes the authenticated actor the owner. The
    //    binding is local administration, not a request field.
    for actor in [&owner, &revoked] {
        handler
            .bind_private_actor(&coglet, &source, 1, actor)
            .await
            .unwrap();
    }
    let positive = hub_session
        .request(read(&coglet, &path, &owner, 10))
        .await
        .unwrap();
    if private_error {
        assert_bare_denial(&positive);
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, &path, &granted_unbound, 104))
                .await
                .unwrap(),
        );
        {
            let service = handler.inner.services.lock().unwrap()[&coglet].clone();
            let service = service.lock().unwrap();
            let records = serde_json::to_string(service.records()).unwrap();
            assert!(
                (records.contains("private-action-error-marker")
                    || records.contains(&hex::encode("private-action-error-marker")))
                    && (records.contains("hello-private-detail")
                        || records.contains(&hex::encode("hello-private-detail"))),
                "actual accepted terminal and details must be committed, not merely rejected on input"
            );
            assert!(
                service.private_read_gate(&owner, &path).is_err(),
                "unknown action provenance must refuse the owner too, never mislabel as owner-positive"
            );
        }
        for actor in [&owner, &granted_unbound] {
            assert_bare_denial(
                &hub_session
                    .request(read(&coglet, "/data/derived-private", actor, 105))
                    .await
                    .unwrap(),
            );
        }
        serving_device.abort();
        serving_hub.abort();
        let _ = serving_device.await;
        let _ = serving_hub.await;
        device.close().await;
        hub.close().await;
        return;
    }
    assert!(
        positive["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{positive}"
    );

    assert_eq!(
        positive["correlation_id"],
        read(&coglet, &path, &owner, 10)["correlation_id"]
    );
    let first_baseline = archive_snapshot(&handler, &coglet);
    assert_eq!(
        hub_session
            .request(read(&coglet, "/data/derived-private", &owner, 101))
            .await
            .unwrap()["result"]["text"],
        "private-derived"
    );
    assert!(
        handler.inner.services.lock().unwrap()[&coglet]
            .lock()
            .unwrap()
            .private_read_gate(&owner, crate::heard::PATH)
            .is_ok(),
        "owner file-classification control before UTF-8 paging"
    );
    // The heard archive (its own retained file provenance) over the same path.
    let heard = crate::heard::PATH;
    let archive = hub_session
        .request(read(&coglet, heard, &owner, 14))
        .await
        .unwrap();
    // A binary archive cannot be served by the UTF-8 paging contract. Do not
    // disclose that post-authorization distinction: errors have no private
    // publication custody and must match a missing/inaccessible item's refusal.
    assert_bare_denial(&archive);
    // Range validity can depend on private bytes too. Neither a bound owner nor
    // another actor learns existence/length from a detailed read error.
    for (n, actor) in [(140, &owner), (141, &granted_unbound), (142, &ungranted)] {
        let mut range = read(&coglet, &path, actor, n);
        range["params"]["offset"] = json!(u64::MAX);
        let denied = hub_session.request(range).await.unwrap();
        assert_bare_denial(&denied);
        let missing = hub_session
            .request(read(&coglet, "@step/999999999", actor, n + 10))
            .await
            .unwrap();
        assert_bare_denial(&missing);
        assert_eq!(denied["error"], missing["error"]);
    }
    for (n, actor) in [(15, &granted_unbound), (16, &ungranted)] {
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, heard, actor, n))
                .await
                .unwrap(),
        );
    }
    // Unbound-but-granted and ungranted stay refused even with others bound.
    for (n, actor) in [(11, &granted_unbound), (12, &ungranted)] {
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, &path, actor, n))
                .await
                .unwrap(),
        );
    }
    // Exact authority intersection remains required even for the bound owner.
    let mut wrong_ticket = read(&coglet, &path, &owner, 17);
    wrong_ticket["context"]["ticket"] = json!("cc".repeat(16));
    assert_bare_denial(&hub_session.request(wrong_ticket).await.unwrap());
    let other_target = format!("coglet:{}", SecretKey::from_bytes(&[45; 32]).public());
    assert_bare_denial(
        &hub_session
            .request(read(&other_target, &path, &owner, 18))
            .await
            .unwrap(),
    );

    // 3. Wrong correlation: reusing the owner's exact correlation ID as another
    //    actor returns a refusal bound to the new request, never the cached reply.
    let mut replay = read(&coglet, &path, &granted_unbound, 10);
    replay["correlation_id"] = read(&coglet, &path, &owner, 10)["correlation_id"].clone();
    assert_bare_denial(&hub_session.request(replay).await.unwrap());
    let mut malformed = read(&coglet, &path, &owner, 13);
    malformed["correlation_id"] = json!("not-a-correlation");
    // The authenticated transport itself rejects the malformed envelope.
    assert!(hub_session.request(malformed).await.is_err());
    // 4. Revocation is immediate; re-grant at the same epoch is a new binding.
    handler
        .unbind_private_actor(&coglet, &source, &revoked)
        .await
        .unwrap();
    for p in [path.as_str(), heard] {
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, p, &revoked, 20))
                .await
                .unwrap(),
        );
    }
    // 5. Unknown vs inaccessible within the SAME allowed @step/ prefix.
    // The previous exact-path limit would mask this existence oracle.
    let mut outside = read(&coglet, &path, &owner, 21);
    outside["params"]["path"] = json!("@step/999999");
    assert_eq!(
        code(&hub_session.request(outside).await.unwrap()),
        "permission_denied"
    );

    for (n, actor) in [(22, &owner), (23, &granted_unbound)] {
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, "@step/999999", actor, n))
                .await
                .unwrap(),
        );
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, "/data/copied", actor, n + 20))
                .await
                .unwrap(),
        );
    }

    // 6. Durable reopen: the same decisions come from retained bytes alone.
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    drop(handler);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let reopened = loop {
        match DurableStore::open(&wal).map(|s| s.state().unwrap().clone()) {
            Ok(state) => break state,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(error) => panic!("retired WAL failed to reopen: {error}"),
        }
    };
    assert_eq!(
        reopened["private_bindings"][&source]["role"]["actors"],
        json!([owner]),
        "owner binding retained; revoked actor stays unbound"
    );
    let a1_heard_bytes = reopened["runtime"]["files"][heard]
        .as_str()
        .unwrap()
        .to_owned();
    let a1_heard = crate::heard::decode(Some(&a1_heard_bytes)).unwrap();
    assert_eq!(a1_heard["items"].as_array().unwrap().len(), 1);
    assert_eq!(a1_heard["items"][0]["heard"], "hello");
    // The established Node producer and public SurfaceSession read-reply route
    // construct the exact same deterministic heard bytes independently.
    let node_wal = root.path().join("node-control.wal");
    crate::execution::seed_classified_heard(&node_wal, &coglet, |_| {});
    let node_store = DurableStore::open(&node_wal).unwrap();
    assert_eq!(
        node_store.state().unwrap()["runtime"]["files"][heard],
        a1_heard_bytes
    );
    drop(node_store);
    assert_eq!(reopened["private_bindings"][&source]["epoch"], 1);
    let retained = &reopened["private_step_provenance"][step.to_string()];
    assert_eq!(retained["tainted"], false);
    assert_eq!(retained["sources"][0]["source"], source);
    assert_eq!(retained["sources"][0]["ownership_epoch"], 1);
    assert_eq!(retained["sources"][0]["owner"], coglet);

    // 7. A fresh handler over the retained WAL: a fenced (prepared) transfer
    //    refuses even the bound owner. Uses local administration only.
    let mut config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root,
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                contract_profile: Default::default(),
                gateway_origin: None,
                trusted_extension_catalog: None,
                trusted_extension_catalogs: None,
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec![
                        "@step/".into(),
                        crate::heard::PATH.into(),
                        "/data/".into(),
                        "/logs/".into(),
                    ],
                    write_paths: vec![],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    config
        .targets
        .insert(other.clone(), config.targets[&coglet].clone());
    let handler = Arc::new(
        DeviceHandler::new(
            config.clone(),
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let reopened_positive = hub_session
        .request(read(&coglet, &path, &owner, 50))
        .await
        .unwrap();
    assert!(
        reopened_positive["result"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("speech.start")),
        "{reopened_positive}"
    );
    assert_bare_denial(
        &hub_session
            .request(read(&coglet, &path, &revoked, 51))
            .await
            .unwrap(),
    );
    assert!(
        handler
            .authorize_private_export(&coglet, &source, "speech.position", &owner)
            .is_ok(),
        "reopened handler keeps the owner binding"
    );
    let baseline = archive_snapshot(&handler, &coglet);
    assert_eq!(
        baseline, first_baseline,
        "same exact offline archive after original WAL reopen"
    );
    let terms = Terms {
        router: hub.id().to_string(),
        source: source.clone(),
        transfer_id: "ab".repeat(16),
        old_coglet: coglet.clone(),
        new_coglet: other.clone(),
        old_runtime: device.id().to_string(),
        new_runtime: device.id().to_string(),
        old_delegation_generation: 9,
        new_delegation_generation: 9,
        old_epoch: 1,
        new_epoch: 2,
        event_kinds: vec!["speech.position".into(), "speech.start".into()],
    };
    let preparation = Preparation::sign(terms, &hub_key).unwrap();
    handler.pin_private_transfer(&preparation).await.unwrap();
    let ack = handler
        .prepare_private_transfer(&preparation, &device_key)
        .await
        .unwrap();
    assert!(
        handler
            .authorize_private_export(&coglet, &source, "speech.position", &owner)
            .is_err(),
        "fenced owner must be refused"
    );
    assert_bare_denial(
        &hub_session
            .request(read(&coglet, &path, &owner, 52))
            .await
            .unwrap(),
    );
    // Complete the actual receiver saga with its retained ACK (one distinct
    // runtime hosts both targets). No Ack::sign or provenance mutation in tests.
    let commit =
        coglet_proto::private_ownership::Commit::sign(&preparation, &[ack], &hub_key).unwrap();
    handler.commit_private_transfer(&commit).await.unwrap();
    assert_eq!(archive_snapshot(&handler, &coglet), baseline);
    handler
        .bind_private_actor(&other, &source, 2, &owner)
        .await
        .unwrap();
    assert!(
        handler
            .authorize_private_export(&other, &source, "speech.position", &owner)
            .is_ok()
    );
    assert_bare_denial(
        &hub_session
            .request(read(&coglet, &path, &owner, 53))
            .await
            .unwrap(),
    );
    assert_bare_denial(
        &hub_session
            .request(read(&other, heard, &owner, 54))
            .await
            .unwrap(),
    );
    let b_service = handler
        .inner
        .services
        .lock()
        .unwrap()
        .get(&other)
        .unwrap()
        .clone();
    let b_step = append_archive_turn(b_service, &other, 4, 3, "7");
    let b_path = format!("@step/{b_step}");
    let b_positive = hub_session
        .request(read(&other, &b_path, &owner, 55))
        .await
        .unwrap();
    assert!(
        b_positive["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{b_positive}"
    );
    let b_baseline = archive_snapshot(&handler, &other);
    assert_eq!(
        hub_session
            .request(read(&other, "/data/derived-private", &owner, 102))
            .await
            .unwrap()["result"]["text"],
        "private-derived"
    );
    assert!(
        handler.inner.services.lock().unwrap()[&other]
            .lock()
            .unwrap()
            .private_read_gate(&owner, heard)
            .is_ok()
    );

    let old_terms = preparation.terms();
    let reverse = Preparation::sign(
        Terms {
            transfer_id: "cd".repeat(16),
            old_coglet: other.clone(),
            new_coglet: coglet.clone(),
            old_epoch: 2,
            new_epoch: 3,
            ..old_terms
        },
        &hub_key,
    )
    .unwrap();
    handler.pin_private_transfer(&reverse).await.unwrap();
    let reverse_ack = handler
        .prepare_private_transfer(&reverse, &device_key)
        .await
        .unwrap();
    let reverse_commit =
        coglet_proto::private_ownership::Commit::sign(&reverse, &[reverse_ack], &hub_key).unwrap();
    handler
        .commit_private_transfer(&reverse_commit)
        .await
        .unwrap();
    handler
        .bind_private_actor(&coglet, &source, 3, &owner)
        .await
        .unwrap();
    assert!(
        handler
            .authorize_private_export(&coglet, &source, "speech.position", &owner)
            .is_ok(),
        "fresh exact A3 binding is a control, not inheritance"
    );
    assert_eq!(archive_snapshot(&handler, &coglet), baseline);
    assert_eq!(archive_snapshot(&handler, &other), b_baseline);
    for (n, target, p) in [(56, &coglet, &path), (57, &other, &b_path)] {
        assert_bare_denial(
            &hub_session
                .request(read(target, p, &owner, n))
                .await
                .unwrap(),
        );
    }
    // A genuinely new accepted item adds epoch THREE to the same retained
    // heard file. Its old epoch-one item is not rewritten or reclassified.
    let a_service = handler
        .inner
        .services
        .lock()
        .unwrap()
        .get(&coglet)
        .unwrap()
        .clone();
    let mixed_step = append_archive_turn(a_service, &coglet, 5, 5, "7");
    let mixed_path = format!("@step/{mixed_step}");
    assert!(
        handler.inner.services.lock().unwrap()[&coglet]
            .lock()
            .unwrap()
            .private_read_gate(&owner, heard)
            .is_err(),
        "mixed epoch refusal precedes binary UTF-8 paging"
    );
    assert_bare_denial(
        &hub_session
            .request(read(&coglet, "/data/derived-private", &owner, 103))
            .await
            .unwrap(),
    );
    for (n, p) in [(58, heard), (59, mixed_path.as_str()), (60, path.as_str())] {
        assert_bare_denial(
            &hub_session
                .request(read(&coglet, p, &owner, n))
                .await
                .unwrap(),
        );
    }
    // Offline portable archives are NOT receiver export authority. Retain and
    // validate exact archives independently of current manage decisions.
    let mixed_baseline = archive_snapshot(&handler, &coglet);
    for bytes in [&baseline.1, &b_baseline.1, &mixed_baseline.1] {
        let archive: Value = coglet_types::decode("trace", bytes)
            .unwrap()
            .deserialized()
            .unwrap();
        crate::Runtime::import_trace(&archive).unwrap();
    }
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    drop(handler);
    // Reopen the original WAL (never a copied live WAL) and assert genuine
    // mixed provenance plus byte-identical historical records/heard snapshots.
    let state = DurableStore::open(&wal).unwrap();
    let retained = state.state().unwrap();
    let mixed_heard = crate::heard::decode(retained["runtime"]["files"][heard].as_str()).unwrap();
    assert_eq!(mixed_heard["items"].as_array().unwrap().len(), 2);
    assert_eq!(mixed_heard["items"][0], a1_heard["items"][0]);
    assert_eq!(mixed_heard["items"][1]["item"], "7".repeat(32));
    assert_eq!(mixed_heard["items"][1]["heard"], "hello");
    let file_prov = &retained["private_file_provenance"][heard];
    assert_eq!(file_prov["tainted"], false);
    let epochs: BTreeSet<_> = file_prov["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["ownership_epoch"].as_u64().unwrap())
        .collect();
    assert_eq!(epochs, BTreeSet::from([1, 3]));
    let step_epochs: BTreeSet<_> =
        retained["private_step_provenance"][mixed_step.to_string()]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["ownership_epoch"].as_u64().unwrap())
            .collect();
    assert_eq!(step_epochs, BTreeSet::from([1, 3]));
    assert!(
        file_prov["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["source"] == source && p["owner"] == coglet)
    );
    let old_records: Vec<Value> = serde_json::from_slice(&baseline.0).unwrap();
    assert_eq!(
        &state.records()[..old_records.len()],
        old_records.as_slice()
    );
    drop(state);
    let setup = archive_setup(&coglet);
    let mut reopened = RuntimeService::open_completed(&wal, &setup, 128).unwrap();
    assert_eq!(
        crate::cbor(
            &reopened
                .export_trace(&setup["inputs"]["trace_id"], 1_000_000)
                .unwrap()
        )
        .unwrap(),
        mixed_baseline.1
    );
    assert!(
        reopened
            .receiver_read_for(&owner, &mixed_path, 0, 4096)
            .is_err()
    );
    assert!(reopened.receiver_read_for(&owner, heard, 0, 4096).is_err());
    drop(reopened);
    let b_store = DurableStore::open(&other_wal).unwrap();
    let b_state = b_store.state().unwrap();
    let b_heard = crate::heard::decode(b_state["runtime"]["files"][heard].as_str()).unwrap();
    assert_eq!(b_heard["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        b_heard["items"][0]["item"],
        "7".repeat(32),
        "B2 has its own item, not A1's item four"
    );
    let b_sources = b_state["private_file_provenance"][heard]["sources"]
        .as_array()
        .unwrap();
    assert_eq!(b_sources.len(), 1);
    assert_eq!(b_sources[0]["ownership_epoch"], 2);
    assert_eq!(b_sources[0]["owner"], other);
    assert_eq!(b_sources[0]["source"], source);
    drop(b_store);
    let handler = Arc::new(
        DeviceHandler::new(
            config,
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
    let serving_device = tokio::spawn(device_session.clone().serve(handler.clone()));
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    assert!(
        handler
            .authorize_private_export(&coglet, &source, "speech.position", &owner)
            .is_ok()
    );
    for (n, target, p) in [
        (61, &coglet, heard),
        (62, &coglet, mixed_path.as_str()),
        (63, &other, b_path.as_str()),
    ] {
        assert_bare_denial(
            &hub_session
                .request(read(target, p, &owner, n))
                .await
                .unwrap(),
        );
    }
    assert_eq!(archive_snapshot(&handler, &coglet), mixed_baseline);
    assert_eq!(archive_snapshot(&handler, &other), b_baseline);
    serving_device.abort();
    serving_hub.abort();
    let _ = serving_device.await;
    let _ = serving_hub.await;
    drop(handler);
    drop(hub_session);
    drop(device_session);
    hub.close().await;
    device.close().await;
}
