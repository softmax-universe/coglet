//! Actual installed common-device construction. Browser transport is a fixture,
//! not native signing/enrollment, an effect, or live provider acceptance.
use super::*;
use coglet_runtime::browser_work::BrowserBinding;
use coglet_runtime::digest;
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN};
const INTENT: &str = include_str!("../../../../spec/catalogs/intent.catalog.v2.json");
const BROWSER: &str =
    include_str!("../../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json");
const FACE_OPS: &[&str] = &[
    "intent.request",
    "intent.cancel",
    "speech.work_result",
    "speech.speak_chunk",
];
#[path = "browser_installed_owner_tests.rs"]
mod installed_owner;
async fn run(mode: &str, seed: u8) {
    let executor_target = format!("coglet:{}", key(seed, 6).public());
    let mut options = Options::default();
    options.additional_grants = METHODS
        .iter()
        .map(|method| Grant {
            method: (*method).into(),
            target: Some(executor_target.clone()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        })
        .collect();
    let mut env = Env::new(seed, options).await.unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&env.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = env.coglet.clone();
    let executor_key = key(seed, 6);
    let executor = format!("coglet:{}", executor_key.public());
    let source = format!("surface:{}", key(seed, 5).public());
    let speech_source = format!("surface:{}", key(seed, 4).public());
    let adapter_source = format!("surface:{}", key(seed, 7).public());
    let browser_code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM").expect("compiled browser guest"),
    )
    .unwrap();
    let face_code =
        std::fs::read(std::env::var_os("COGLET_FACE_WASM").expect("compiled Face guest")).unwrap();
    let pin = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: executor.clone(),
        wasm_sha256: digest(&browser_code),
        browser_adapter: adapter_source.clone(),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    env.retire_handler().await;
    let mut target = env.config.targets[&owner].clone();
    if matches!(mode, "owner-provider-swift" | "owner-surface02") {
        target.contract_profile = coglet_runtime::ContractProfile::Surface02;
    }
    target.trusted_extension_catalog = Some(serde_json::from_value(json!({"json":INTENT,"sha256":INTENT_PIN,"additional":[{"json":BROWSER,"sha256":BROWSER_PIN}]})).unwrap());
    env.config.targets.insert(owner.clone(), target.clone());
    env.config.targets.insert(executor.clone(), target);
    env.config.catalog = json!([{"events":["intent.assign","intent.report","browser.stopped","speech.work_intent","speech.start","speech.end","speech.barge_in"],"reads":[],"actions":["browser.open","browser.keep","intent.complete","intent.request","intent.cancel","speech.work_result","speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"]}]);
    let operations = json!([
        "intent.assign",
        "intent.complete",
        "browser.open",
        "browser.keep",
        "browser.stopped",
        "intent.request",
        "intent.cancel",
        "intent.report",
        "speech.work_intent",
        "speech.start",
        "speech.end",
        "speech.barge_in",
        "speech.work_result",
        "speech.speak_chunk"
    ]);
    let mut adapters = Vec::new();
    for (i, target) in [&owner, &executor].into_iter().enumerate() {
        let binding_path = env.root.join(format!("binding-{i}.json"));
        std::fs::write(&binding_path, serde_json::to_vec(&json!({"surface":if i==0 {&speech_source} else {&adapter_source},"permitted_coglets":[target]})).unwrap()).unwrap();
        adapters.push(coglet_runtime::AdapterConfig { socket:env.root.join(format!("adapter-{i}.sock")), binding:binding_path, uid:unsafe {libc::getuid()}, coglet:target.clone(), grants:Some(json!({"coglet":target,"operations":operations,"resources":["audio.mic","audio.speaker"]})) });
    }
    let authority_path = env.root.join("authority.sqlite");
    {
        let authority = Authority::open(&authority_path).unwrap();
        authority
            .accept_delegation(
                env.hub.id(),
                env.endpoint.id(),
                &executor,
                &Env::delegation_for(
                    &executor_key,
                    &executor,
                    env.hub.id().to_string(),
                    env.endpoint.id().to_string(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &METHODS,
                ),
                || Some(T0),
            )
            .unwrap();
    }
    let handler = if mode.starts_with("owner-supervisor") {
        // Production constructor reserves speech before any recovery/listener.
        DeviceHandler::new_with_browser_original_adapters(
            env.config.clone(),
            Authority::open(&authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            adapters,
            pin.clone(),
            owner.clone(),
        )
    } else {
        DeviceHandler::new_with_browser_work_adapters(
            env.config.clone(),
            Authority::open(&authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            adapters,
            pin.clone(),
        )
    }
    .unwrap();
    env.serve = tokio::spawn(serve(env.device_session.clone(), handler.clone()));
    env.handler = Some(handler.clone());
    let budgets = json!({"compute":1_000_000_000,"compute_mode":native_compute_mode(),"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000});
    let face_manifest = json!({"version":"1.0","id":owner,"subscriptions":["speech.work_intent","intent.report","speech.start","speech.end","speech.barge_in"],"required_capabilities":FACE_OPS,"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":budgets});
    let face_config = serde_json::to_vec(&json!({"catalog_sha256":INTENT_PIN,"speech_source":speech_source,"router_source":source,"executor":executor,"timeout_us":if mode == "owner-supervisor-remote-timeout-denied" {2_000_000} else {29_999_890},"browser":pin})).unwrap();
    let identity = serde_json::to_vec(&json!({"coglet":owner})).unwrap();
    let patch = env.bundle_code(
        1,
        None,
        &[
            ("face/work.json", &face_config),
            ("face/identity.json", &identity),
        ],
        &face_code,
        &face_manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    assert_eq!(
        env.install(&patch.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    env.coglet = executor.clone();
    env.coglet_key = executor_key;
    let browser_manifest = json!({"version":"1.0","id":executor,"subscriptions":["intent.assign","browser.stopped"],"required_capabilities":["browser.open","browser.keep","intent.complete"],"exclusive_outputs":[],"budgets":budgets});
    let executor_source = if mode.starts_with("owner-") {
        format!("surface:{}", key(seed, 8).public())
    } else {
        source.clone()
    };
    let config=serde_json::to_vec(&json!({"binding":pin,"router_source":executor_source,"owner":owner,"origins":["https://example.com"]})).unwrap();
    let patch = env.bundle_code(
        1,
        None,
        &[("browser-work/config.json", &config)],
        &browser_code,
        &browser_manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    assert_eq!(
        env.install(&patch.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let origin = handler.share_service(&owner).unwrap();
    env.coglet = owner.clone();
    let request = env.request("hub.start", json!({}));
    assert_eq!(env.call(request).await["result"]["state"], "applied");
    if mode.starts_with("owner-supervisor") {
        // No socket pump initializes the embedded fixture's trusted clock.
        origin.lock().unwrap().supervised_now().unwrap();
    }
    origin.lock().unwrap().supervised_clock_mapping().unwrap();
    handler
        .select_browser_clock_origin(&owner, &pin)
        .await
        .unwrap();
    env.coglet = executor;
    let request = env.request("hub.start", json!({}));
    assert_eq!(env.call(request).await["result"]["state"], "applied");
    handler
        .verify_browser_clock_origin(&owner, &pin)
        .await
        .unwrap();
    // Provision speech authority before starting either source's receive lease.
    handler
        .provision_private_owner(
            &owner,
            &speech_source,
            if mode == "owner-open-speech-start" {
                vec!["speech.start".into(), "speech.work_intent".into()]
            } else {
                vec!["speech.work_intent".into()]
            },
            Default::default(),
        )
        .await
        .unwrap();
    let remote = if mode.starts_with("owner-supervisor-remote") {
        Some(installed_owner::remote_hub(&env, seed, &owner, &pin, digest(&face_code)).await)
    } else {
        None
    };
    let (stream, peer) =
        if mode == "owner-provider-swift" {
            let path = std::env::var_os("COGLET_INSTALLED_SWIFT_SOCKET").expect("Swift socket");
            let metadata =
                std::env::var_os("COGLET_INSTALLED_SWIFT_METADATA").expect("Swift metadata");
            let clock = origin.lock().unwrap().supervised_clock_mapping().unwrap().0;
            std::fs::write(metadata, serde_json::to_vec(&json!({
            "identity": pin.browser_adapter, "executor": pin.browser_executor, "clock": clock
        })).unwrap()).unwrap();
            // External SDK is the sole actual browser peer. The unused pair exists
            // only to retain the unchanged negative-fixture helper signature.
            let (unused, peer) = std::os::unix::net::UnixStream::pair().unwrap();
            drop(unused);
            (std::os::unix::net::UnixStream::connect(path).unwrap(), peer)
        } else {
            std::os::unix::net::UnixStream::pair().unwrap()
        };
    let pressure = stream.try_clone().unwrap();
    // Explicit trusted-native transport fixture ONLY; no signing/enrollment proof.
    let browser = handler
        .attach_browser_work_stream(&owner, &pin, stream, Duration::from_secs(60))
        .await
        .unwrap();
    installed_owner::run_owner(
        mode, &mut env, &handler, &owner, &pin, browser, peer, pressure, remote,
    )
    .await;
}
