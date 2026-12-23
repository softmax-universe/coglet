//! Signed installed construction through the actual common-epoch DeviceHandler.
//! Ephemeral fixture keys and a socket-pair browser peer are NOT deployment
//! credentials, typed S4a enrollment, browser effects, or live provider acceptance.
use super::*;
#[path = "browser_installed_owner_denial.rs"]
mod denial;
#[path = "browser_installed_provider_peer.rs"]
mod provider_peer;
#[path = "browser_installed_supervisor.rs"]
mod supervisor;
use coglet_hub::{
    Kernel, Store, memory_boundary::Witness, operator::service::Service, work_router::WitnessPin,
};
use std::io::{Read, Write};

macro_rules! owner_cases {
    ($($name:ident => ($mode:literal, $seed:literal)),* $(,)?) => {$(
        #[ignore = "requires COGLET_FACE_WASM and COGLET_BROWSER_WORK_WASM"]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() { super::run($mode, $seed).await; }
    )*};
}
owner_cases! {
    installed_router_constructs_from_signed_common_device => ("owner-live", 171),
    installed_router_requires_independent_browser_keep_grant => ("owner-no-keep", 172),
    installed_router_rechecks_stopped_origin => ("owner-stop", 173),
    installed_router_rechecks_stopped_executor => ("owner-executor-stop", 174),
    installed_router_denies_unapproved_compiled_request => ("owner-unapproved", 175),
    installed_router_approved_request_enters_actual_consumer => ("owner-approved", 175),
    installed_router_compiled_complete_and_report => ("owner-complete", 175),
    installed_router_original_provider_terminal => ("owner-provider", 175),
    installed_router_provider_store_origin_revoke => ("owner-provider-store-origin", 175),
    installed_router_provider_store_executor_revoke => ("owner-provider-store-executor", 175),
    installed_router_provider_store_origin_expiry_at_write => ("owner-provider-expiry-origin", 175),
    installed_router_provider_store_executor_expiry_at_write => ("owner-provider-expiry-executor", 175),
    installed_router_origin_stop_after_open_no_keep => ("owner-open-origin-stop", 175),
    installed_router_executor_stop_after_open_no_keep => ("owner-open-executor-stop", 175),
    installed_router_provider_disclosure_absent_fixed_failure => ("owner-provider-denied", 175),
    installed_router_next_speech_start_fences_before_ordinary_cancel => ("owner-open-speech-start", 175),
    installed_router_swift_typed_browser_and_original_provider => ("owner-provider-swift", 175),
    installed_router_surface02_constructs => ("owner-surface02", 175),
    installed_router_resumes_original_wouldblock_cursor => ("owner-cursor", 175),
    installed_supervisor_original_peer_startup_and_fence => ("owner-supervisor", 175),
    installed_supervisor_compiled_terminal_uses_finite_original_driver => ("owner-supervisor-driver", 175),
    installed_supervisor_explicit_disclosure_denial_uses_compiled_failure => ("owner-supervisor-driver-denied", 175),
    installed_supervisor_child_recipient_drives_original_compiled_terminal => ("owner-supervisor-child", 175),
    installed_supervisor_remote_compiled_delayed_execution_and_original_terminal => ("owner-supervisor-remote", 175),
    installed_supervisor_remote_denied_open_and_approved_second_call => ("owner-supervisor-remote-denied", 175),
    installed_supervisor_remote_execution_and_disclosure_denied_deadline_terminal => ("owner-supervisor-remote-timeout-denied", 175),
}

fn witness(env: &Env, target: &str) -> Witness {
    Witness {
        hub: env.hub.id(),
        device: env.endpoint.id(),
        target: target.into(),
        scope: Scope {
            actor: env.actor.clone(),
            ticket: Some(env.ticket.clone()),
        },
        grant: Grant {
            method: "hub.start".into(),
            target: Some(target.into()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        },
        delegation_generation: DELEGATION_GEN,
    }
}
pub(super) struct RemoteHub {
    pub(super) session: Session,
    pub(super) store: Store,
    _endpoints: (Endpoint, Endpoint),
    serve: JoinHandle<()>,
}
impl Drop for RemoteHub {
    fn drop(&mut self) {
        self.serve.abort();
    }
}

pub(super) async fn remote_hub(
    env: &Env,
    seed: u8,
    owner: &str,
    binding: &BrowserBinding,
    origin_wasm_sha256: String,
) -> RemoteHub {
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(key(seed, 2))
        .bind()
        .await
        .unwrap();
    let hub = Endpoint::builder(presets::Minimal)
        .secret_key(env.hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let root = env.root.join("remote-hub");
    std::fs::create_dir(&root).unwrap();
    let kernel = Kernel::open(&root, hub.id(), Arc::new(|| Some(T0))).unwrap();
    let authority = Authority::open(root.join("kernel.db")).unwrap();
    let pin = |target: &str, role| {
        let mut w = witness(env, target);
        w.grant.method = "hub.inbox".into();
        (w, key(seed, role))
    };
    let (origin, executor) = (pin(owner, 3), pin(&binding.browser_executor, 6));
    let ttl = Duration::from_secs(30);
    authority.open_window(ttl).unwrap();
    let invite = authority
        .issue_invite(
            hub.id(),
            ttl,
            vec![origin.0.grant.clone(), executor.0.grant.clone()],
        )
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    for (w, signer) in [&origin, &executor] {
        authority
            .provision_scope(w.hub, &w.scope, &w.grant)
            .unwrap();
        let delegation = Env::delegation_for(
            signer,
            &w.target,
            w.hub.to_string(),
            w.device.to_string(),
            DELEGATION_GEN,
            DELEGATION_EXPIRES,
            &["hub.inbox"],
        );
        authority
            .accept_delegation(w.hub, w.device, &w.target, &delegation, || Some(T0))
            .unwrap();
    }
    let settings = serde_json::from_value(json!({
        "household":"1".repeat(32), "binding":binding,
        "origin":WitnessPin::of(&origin.0), "executor":WitnessPin::of(&executor.0),
        "origin_surface":format!("surface:{}",key(seed,5).public()),
        "executor_surface":format!("surface:{}",key(seed,8).public()),
        "origin_wasm_sha256":origin_wasm_sha256
    }))
    .unwrap();
    let kernel = kernel.with_browser_work(settings).unwrap();
    kernel.open_window(ttl).await.unwrap();
    let invite = kernel.invite(env.endpoint.id(), ttl, vec![]).await.unwrap();
    let (outgoing, incoming) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(device.connect(hub.addr(), ALPN), async {
            hub.accept().await.unwrap().await.unwrap()
        })
    })
    .await
    .expect("remote fixture QUIC connection deadline");
    let session = Session::new(outgoing.unwrap(), env.endpoint.id(), Role::Device).unwrap();
    let server = Session::new(incoming, hub.id(), Role::Hub).unwrap();
    let token = kernel.transport_connected(server.peer()).await.unwrap();
    let service = Arc::new(Service::unprovisioned(kernel));
    let serve = tokio::spawn(async move {
        let _ = server
            .clone()
            .serve(service.connection(server, token))
            .await;
    });
    let reply = session.request(json!({"method":"hub.enroll","target":null,"timeout_ms":5000,
        "correlation_id":"b".repeat(32),"params":{"offer":{"versions":["2.0"]},"invite":invite}
    })).await.unwrap();
    assert_eq!(reply["type"], "reply", "{reply}");
    RemoteHub {
        session,
        store: Store::open(root.join("kernel.db")).unwrap(),
        _endpoints: (hub, device),
        serve,
    }
}
fn wire(
    peer: &mut std::os::unix::net::UnixStream,
    browser: &mut coglet_runtime::socket::BrowserWorkAdapterSession,
    message: Value,
) {
    let bytes = coglet_runtime::cbor(&message).unwrap();
    peer.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
    peer.write_all(&bytes).unwrap();
    assert!(
        browser
            .poll_receive()
            .unwrap_or_else(|e| panic!("{} admission: {e}", message["type"]))
            .is_ready()
    );
    assert!(browser.poll_control().unwrap().is_ready());
}
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_owner(
    mode: &str,
    env: &mut Env,
    handler: &DeviceHandler,
    owner: &str,
    binding: &BrowserBinding,
    mut browser: coglet_runtime::socket::BrowserWorkAdapterSession,
    mut peer: std::os::unix::net::UnixStream,
    pressure: std::os::unix::net::UnixStream,
    remote: Option<RemoteHub>,
) {
    // OpenSSL/key generation and the loopback TLS handshake block. Prepare the
    // provider fixture before negotiating either browser or speech health;
    // otherwise setup alone can consume their unchanged 3s receive leases.
    let provider_fixture =
        (mode.starts_with("owner-provider") || mode.starts_with("owner-supervisor")).then(|| {
            provider_peer::pair_with_ingress_wait(
                Duration::from_secs(60),
                mode == "owner-supervisor-remote-denied",
            )
        });
    let runtime = handler.share_service(&binding.browser_executor).unwrap();
    let now = || {
        runtime
            .lock()
            .unwrap()
            .supervised_clock_mapping()
            .unwrap()
            .0
    };
    if mode == "owner-provider-swift" {
        // The actual Swift SDK is the sole peer, without raw fixture frames.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        let mut admitted = 0;
        while admitted < 3 {
            assert!(std::time::Instant::now() < until, "Swift SDK negotiation");
            if browser.poll_receive().unwrap().is_ready() {
                admitted += 1;
            }
            let _ = browser.poll_control().unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    } else {
        wire(
            &mut peer,
            &mut browser,
            json!({"type":"hello","body":{
        "surface":binding.browser_adapter,"offer":{"versions":["0.2","0.1"]},"clock":now(),
        "correlation_id":"a".repeat(32)}}),
        );
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut header = [0; 4];
        peer.read_exact(&mut header).unwrap();
        let mut reply = vec![0; u32::from_be_bytes(header) as usize];
        peer.read_exact(&mut reply).unwrap();
        let reply: Value = coglet_types::decode_profile(&reply)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(reply["type"], "hello_reply");
        let catalog: Value = serde_json::from_str(BROWSER).unwrap();
        let mut entries = Vec::new();
        for (name, resources) in catalog["entries"].as_object().unwrap() {
            if name != "browser.control" {
                continue;
            }
            let mut entry = json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":resources,"schemas":{}});
            for (op, spec) in catalog["operations"].as_object().unwrap() {
                if spec["entry"] != *name
                    || !matches!(
                        op.as_str(),
                        "browser.open" | "browser.keep" | "browser.stopped"
                    )
                {
                    continue;
                }
                let direction = match spec["direction"].as_str().unwrap() {
                    "event" => "events",
                    "read" => "reads",
                    _ => "actions",
                };
                entry[direction].as_array_mut().unwrap().push(json!(op));
                entry["schemas"][op] = spec["input"].clone();
            }
            entries.push(entry);
        }
        wire(
            &mut peer,
            &mut browser,
            json!({"type":"capabilities","body":{
        "revision":1,"clock":now(),"entries":entries,"correlation_id":"b".repeat(32)}}),
        );
        let operations = if mode == "owner-no-keep" {
            vec!["browser.open", "browser.stopped"]
        } else {
            vec!["browser.open", "browser.keep", "browser.stopped"]
        };
        wire(
            &mut peer,
            &mut browser,
            json!({"type":"grants","body":{
        "epoch":1,"entries":[{"coglet":binding.browser_executor,"operations":operations,
        "resources":[],"expires":now()+30_000_000}],"correlation_id":"c".repeat(32)}}),
        );
    }
    if mode == "owner-provider-swift" {
        assert_eq!(
            browser.session().grant_epoch(),
            1,
            "actual SDK grant snapshot admitted"
        );
        browser.session().translate_action(&json!({
            "id": "0".repeat(32), "coglet": binding.browser_executor,
            "capability": "browser.open", "args": {"url":"https://example.com/","task_label":"Face browser"},
            "deadline": now()+1_000_000,"correlation_id":"0".repeat(32)
        }), now()).expect("actual negotiated SDK operation authority, no dispatch");
    }
    let open_only =
        matches!(mode, "owner-approved" | "owner-cursor") || mode.starts_with("owner-open-");
    let store_path = env.root.join("authority.sqlite");
    let origin_witness = witness(env, owner);
    let executor_witness = witness(env, &binding.browser_executor);
    let household = "1".repeat(32);
    if mode.starts_with("owner-supervisor") {
        supervisor::run(
            env,
            handler,
            owner,
            binding,
            browser,
            &mut peer,
            provider_fixture.unwrap(),
            (mode != "owner-supervisor").then_some(mode.ends_with("-denied")),
            mode == "owner-supervisor-child",
            mode == "owner-supervisor-remote-timeout-denied",
            remote.as_ref(),
        )
        .await;
        drop(pressure);
        return;
    }
    let opening = coglet_hub::browser_installed_owner::open(
        Store::open(&store_path).unwrap(),
        handler,
        &household,
        binding,
        browser,
        origin_witness,
        executor_witness,
        Duration::from_secs(30),
    );
    tokio::pin!(opening);
    let result = loop {
        tokio::select! {
            result = &mut opening => break result,
            _ = tokio::time::sleep(Duration::from_millis(100)), if mode != "owner-provider-swift" => {
                // This same raw fixture peer must send real health during async
                // signed authentication, just as the independent Swift SDK does.
                let health = coglet_runtime::cbor(&json!({"type":"health","body":{
                    "state":"ready","clock":now(),"pending":0,"correlation_id":"f".repeat(32)}})).unwrap();
                peer.write_all(&(health.len() as u32).to_be_bytes()).unwrap();
                peer.write_all(&health).unwrap();
            }
        }
    };
    if mode == "owner-no-keep" {
        assert!(
            result.is_err(),
            "intent grants cannot substitute browser.keep"
        );
    } else {
        let mut router = result.expect("actual signed installed construction");
        assert!(
            !router.poll().unwrap(),
            "idle compiled guests manufacture no work/result"
        );
        if open_only
            || mode.starts_with("owner-provider")
            || matches!(mode, "owner-unapproved" | "owner-complete")
        {
            denial::drive_compiled_request(
                env,
                handler,
                owner,
                &mut router,
                &mut peer,
                mode,
                provider_fixture,
                pressure,
            )
            .await;
        } else {
            drop(pressure);
        }
        let stop_origin = matches!(mode, "owner-stop" | "owner-open-origin-stop");
        if stop_origin || matches!(mode, "owner-executor-stop" | "owner-open-executor-stop") {
            env.coglet = if stop_origin {
                owner.into()
            } else {
                binding.browser_executor.clone()
            };
            let request = env.request("hub.stop", json!({}));
            let reply = env.call(request).await;
            assert_eq!(reply["result"]["state"], "applied", "{reply}");
            assert!(
                router.poll().is_err(),
                "stopped actual origin retires owner"
            );
            assert!(router.poll().is_err(), "retirement is sticky");
        }
        if mode != "owner-provider-swift" {
            // Drain queued fixture health before closing: Linux resets a UDS
            // closed with unread peer bytes. Half-close input, then exercise
            // the owner's ordinary EOF retirement without discarding output.
            peer.shutdown(std::net::Shutdown::Write).unwrap();
            for _ in 0..128 {
                if router.poll().is_err() {
                    break;
                }
            }
            assert!(router.poll().is_err(), "original channel retired on EOF");
        }
        drop(router);
    }
    if mode == "owner-provider-swift" {
        return;
    }
    // Parse complete public control/effect frames through EOF on the SAME channel.
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).unwrap();
    let mut cursor = 0;
    let mut effects = Vec::new();
    while cursor < bytes.len() {
        assert!(bytes.len() - cursor >= 4, "no partial control header");
        let len = u32::from_be_bytes(bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        assert!(bytes.len() - cursor >= len, "no partial control body");
        let message: Value = coglet_types::decode_profile(&bytes[cursor..cursor + len])
            .unwrap()
            .deserialized()
            .unwrap();
        if open_only && message["type"] == "act" {
            assert_eq!(
                message["body"]["action"]["coglet"],
                binding.browser_executor
            );
            effects.push(
                message["body"]["action"]["capability"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        } else {
            assert!(
                matches!(
                    message["type"].as_str(),
                    Some("health" | "hello_reply" | "error")
                ),
                "no browser act/read after failure or drop"
            );
        }
        cursor += len;
    }
    if open_only {
        assert_eq!(
            effects,
            vec!["browser.open"],
            "no keep or success without authentic open outcome"
        );
    }
}
