//! Signed compiled installation and the original negotiated grant topology.
use super::*;
use coglet_runtime::browser_work::BrowserRegistration;

pub(super) struct Fixture {
    // Retire negotiated sessions before their owning Env removes the fixture.
    pub(super) face_origin: Option<face::FaceOrigin>,
    pub(super) browser: SurfaceSession,
    pub(super) router: SurfaceSession,
    pub(super) code: Vec<u8>,
    pub(super) manifest: Value,
    pub(super) patch_tip: String,
    pub(super) seed: u8,
    pub(super) local: bool,
    pub(super) face_mode: String,
    pub(super) owner_key: SecretKey,
    pub(super) owner: String,
    pub(super) source: String,
    pub(super) pin: BrowserBinding,
    pub(super) registration: BrowserRegistration,
    pub(super) changed_registrations: Vec<BrowserRegistration>,
    pub(super) omitted: Option<String>,
    pub(super) env: Env,
}

pub(super) async fn install(
    fault: Option<&Value>,
) -> Option<(Fixture, Arc<Mutex<RuntimeService>>)> {
    // Device Session budgets are per authenticated peer, process-wide, and
    // survive fixture retirement. Each case needs its own signing identities.
    static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(180);
    let seed = NEXT.fetch_add(1, Ordering::SeqCst);
    assert!(
        seed >= 180,
        "bounded fixture signing-identity space exhausted"
    );
    let code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM").expect("compiled artifact required"),
    )
    .unwrap();
    let with_face = fault.is_some_and(|c| c["with_face"] == true);
    let local = fault.is_some_and(|c| c["local"] == true);
    let origin_fixture_key = if with_face {
        key(seed - 120, 3)
    } else {
        key(seed, 6)
    };
    let options = Options {
        additional_grants: if local {
            vec![Grant {
                method: "hub.inbox".into(),
                target: Some(format!("coglet:{}", origin_fixture_key.public())),
                generation: GRANT_GEN,
                expires: T0 + 100_000,
            }]
        } else {
            vec![]
        },
        ..Options::default()
    };
    let mut env = Env::new(seed, options).await.unwrap();
    let face_mode = fault
        .and_then(|c| c["face_mode"].as_str())
        .unwrap_or("report");
    let face_seed = seed - 120;
    let owner_key = if with_face {
        key(face_seed, 3)
    } else {
        key(seed, 6)
    };
    let owner = format!("coglet:{}", owner_key.public());
    let source = format!("surface:{}", key(seed, 5).public());
    let pin = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: env.coglet.clone(),
        wasm_sha256: digest(&code),
        browser_adapter: format!("surface:{}", key(seed, 4).public()),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    env.config.targets.get_mut(&env.coglet).unwrap().trusted_extension_catalog=Some(serde_json::from_value(json!({"json":INTENT,"sha256":INTENT_PIN,"additional":[{"json":BROWSER,"sha256":BROWSER_PIN}]})).unwrap());
    env.config.catalog = json!([{"events":["intent.assign","browser.stopped"],"reads":[],"actions":["browser.open","browser.keep","intent.complete"],"exclusive":[]}]);
    env.config.grants = json!({"coglet":env.coglet,"operations":OPS,"resources":[]});
    env.restart_handler().await;
    let config=serde_json::to_vec(&json!({"binding":pin,"router_source":source,"owner":owner,"origins":["https://example.com"]})).unwrap();
    let manifest = json!({"version":"1.0","id":env.coglet,"subscriptions":["intent.assign","browser.stopped"],"required_capabilities":["browser.open","browser.keep","intent.complete"],"exclusive_outputs":[],"budgets":{"compute":1_000_000_000,"compute_mode":native_compute_mode(),"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000}});
    let patch = env.bundle_code(
        1,
        None,
        &[("browser-work/config.json", &config)],
        &code,
        &manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    let installed = env.install(&patch.initial, &env.delegation()).await;
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    let registration = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    let mut changed_registrations = Vec::new();
    if fault.is_none() {
        for field in [
            "browser_executor",
            "wasm_sha256",
            "browser_adapter",
            "intent_catalog_sha256",
            "browser_catalog_sha256",
            "generation",
        ] {
            let mut changed = serde_json::to_value(&pin).unwrap();
            changed[field] = match field {
                "browser_executor" => json!(owner),
                "browser_adapter" => json!(source),
                "generation" => json!(2),
                _ => json!("0".repeat(64)),
            };
            let changed: BrowserBinding = serde_json::from_value(changed).unwrap();
            match env
                .handler
                .as_ref()
                .unwrap()
                .authenticate_browser_registration(&changed)
                .await
            {
                Ok(registration) => changed_registrations.push(registration),
                Err(_) => assert!(
                    matches!(
                        field,
                        "browser_executor"
                            | "wasm_sha256"
                            | "intent_catalog_sha256"
                            | "browser_catalog_sha256"
                    ),
                    "unexpected auth rejection for {field}"
                ),
            }
        }
    }
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let omitted = fault.and_then(|c| c["missing_grant"].as_str());
    let router_grants: Vec<_> = ["intent.assign", "intent.complete"]
        .into_iter()
        .filter(|op| Some(*op) != omitted)
        .collect();
    let browser_grants: Vec<_> = ["browser.open", "browser.keep", "browser.stopped"]
        .into_iter()
        .filter(|op| Some(*op) != omitted)
        .collect();
    let router = session_with_grants(
        shared.clone(),
        &source,
        &env.coglet,
        INTENT,
        &["intent.assign", "intent.complete"],
        &router_grants,
    );
    let browser = session_with_grants(
        shared.clone(),
        &pin.browser_adapter,
        &env.coglet,
        BROWSER,
        &["browser.open", "browser.keep", "browser.stopped"],
        &browser_grants,
    );
    let mut face_origin = if with_face {
        Some(face::FaceOrigin::new(&pin, face_seed, face_mode).await)
    } else {
        None
    };
    if with_face && matches!(face_mode, "unavailable" | "missing-catalog") {
        assert_eq!(
            face_origin.as_ref().unwrap().request_action["capability"],
            "speech.work_result"
        );
        return None; // Compiled Face refused before creating any WorkRouter request.
    }
    if with_face && face_mode == "restart-unprepared" {
        face_origin.take().unwrap().check_origin_restart(None).await;
        return None;
    }
    Some((
        Fixture {
            env,
            code,
            manifest,
            patch_tip: patch.tip,
            seed,
            local,
            face_mode: face_mode.to_owned(),
            owner_key,
            owner,
            source,
            pin,
            registration,
            changed_registrations,
            omitted: omitted.map(str::to_owned),
            router,
            browser,
            face_origin,
        },
        shared,
    ))
}
