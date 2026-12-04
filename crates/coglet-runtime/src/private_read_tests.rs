//! ADR-0038 receiver-side private read slice over the ACTUAL encrypted iroh
//! `Session -> DeviceHandler -> Authority -> runtime WAL` path (`manage.read` of
//! a classified step record). The WAL is seeded with really admitted private
//! events and a heard archive; lifecycle installation is seeded locally. This
//! is NOT the ADR's `private_read_owner_only`/`private_manage_owner_only`
//! acceptance: no streaming/blocked-transport publication fence, general
//! log/status/receipt/error surfaces, or router saga is qualified.
use super::*;
use coglet_proto::{
    private_ownership::{Preparation, Terms},
    signing,
    transport::{ALPN, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::time::Duration;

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
    let root = tempfile::tempdir().unwrap();
    let key = |role: &str| {
        use sha2::{Digest, Sha256};
        SecretKey::from_bytes(&Sha256::digest(format!("private-read-slice:{role}")).into())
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
    let grants = vec![Grant {
        method: "manage.read".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    }];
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
    let (source, step) = crate::execution::seed_classified_heard(&wal, &coglet, |service| {
        service
            .managed_install(
                &json!({"live_commit":"a".repeat(40),"delegation":delegation}),
                &"f".repeat(32),
            )
            .unwrap();
        service.managed_start().unwrap();
    });

    let path = format!("@step/{step}");
    let config = DeviceConfig {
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
    let handler = Arc::new(
        DeviceHandler::new(
            config,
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
    assert_eq!(reopened["private_bindings"][&source]["epoch"], 1);
    let retained = &reopened["private_step_provenance"][step.to_string()];
    assert_eq!(retained["tainted"], false);
    assert_eq!(retained["sources"][0]["source"], source);
    assert_eq!(retained["sources"][0]["ownership_epoch"], 1);
    assert_eq!(retained["sources"][0]["owner"], coglet);

    // 7. A fresh handler over the retained WAL: a fenced (prepared) transfer
    //    refuses even the bound owner. Uses local administration only.
    let config = DeviceConfig {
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
    let other = format!("coglet:{}", SecretKey::from_bytes(&[11; 32]).public());
    let terms = Terms {
        router: hub.id().to_string(),
        source: source.clone(),
        transfer_id: "ab".repeat(16),
        old_coglet: coglet.clone(),
        new_coglet: other,
        old_runtime: device.id().to_string(),
        new_runtime: SecretKey::from_bytes(&[12; 32]).public().to_string(),
        old_delegation_generation: 9,
        new_delegation_generation: 4,
        old_epoch: 1,
        new_epoch: 2,
        event_kinds: vec!["speech.position".into()],
    };
    let preparation = Preparation::sign(terms, &hub_key).unwrap();
    handler.pin_private_transfer(&preparation).await.unwrap();
    handler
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
