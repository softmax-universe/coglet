//! Signed install identity/artifact observations only: no browser enrollment,
//! browser adapter execution, operation grants, or publication authority.
use super::*;
use coglet_runtime::browser_work::BrowserBinding;
use coglet_types::browser_work::{BROWSER_PIN, INTENT_PIN, ROLE};

async fn environment(seed: u8) -> Env {
    Env::new(seed, Options::default()).await.unwrap()
}

fn binding(env: &Env, wat: &str) -> BrowserBinding {
    BrowserBinding {
        role: ROLE.into(),
        browser_executor: env.coglet.clone(),
        wasm_sha256: hex::encode(Sha256::digest(wat::parse_str(wat).unwrap())),
        // A deployment pin only; no adapter is enrolled by this fixture.
        browser_adapter: format!("surface:{}", key(239, 4).public()),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    }
}

async fn install(env: &mut Env) -> PatchFixture {
    let patch = env.bundle(1, None, &[]);
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    let installed = env.install(&patch.initial, &env.delegation()).await;
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    patch
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_install_authenticates_exact_identity_artifact_and_reopens() {
    let mut env = environment(230).await;
    let patch = install(&mut env).await;
    let pin = binding(&env, WASM_WAT);
    assert_eq!(
        pin.browser_executor,
        format!("coglet:{}", env.coglet_key.public())
    );
    let observed = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    assert_eq!(observed.binding(), &pin);
    assert_eq!(observed.revision(), patch.tip);
    assert_eq!(observed.code_generation(), 1);
    assert_eq!(observed.delegation_generation(), DELEGATION_GEN);
    assert_eq!(observed.router(), env.hub.id().to_string());
    assert_eq!(observed.device(), env.endpoint.id().to_string());
    env.handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .check_browser_registration(&observed)
        .unwrap();
    env.restart_handler().await;
    let reopened = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    assert_eq!(reopened.revision(), observed.revision());
    assert_eq!(reopened.code_generation(), observed.code_generation());
    env.handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .check_browser_registration(&observed)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_install_rejects_wrong_wasm_digest() {
    let mut env = environment(231).await;
    install(&mut env).await;
    let mut pin = binding(&env, WASM_WAT);
    pin.wasm_sha256 = "00".repeat(32);
    assert!(pin.valid(), "negative is syntactically valid");
    let error = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap_err();
    assert_eq!(error, "permission_denied: browser artifact mismatch");
    pin = binding(&env, WASM_WAT);
    env.handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_install_requires_installed_consumer_not_just_staged_code() {
    let mut env = environment(232).await;
    let pin = binding(&env, WASM_WAT);
    for staged in [false, true] {
        if staged {
            let patch = env.bundle(1, None, &[]);
            let reply = env.push(&patch).await;
            assert_eq!(reply["result"]["state"], "applied", "{reply}");
        }
        let error = env
            .handler
            .as_ref()
            .unwrap()
            .authenticate_browser_registration(&pin)
            .await
            .unwrap_err();
        assert_eq!(
            error, "unavailable: browser consumer not installed",
            "staged={staged}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_code_replacement_fences_old_registration_and_rejects_stale_base() {
    let mut env = environment(233).await;
    let first = install(&mut env).await;
    let pin = binding(&env, WASM_WAT);
    let observed = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    let replacement_wat = WASM_WAT.replace("i32.const 0))", "i32.const 1))");
    let second = env.bundle_wasm(2, Some(&first.tip), &[], &replacement_wat);
    let replaced = env.push(&second).await;
    assert_eq!(replaced["result"]["state"], "applied", "{replaced}");
    let handler = env.handler.as_ref().unwrap();
    let error = handler
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .check_browser_registration(&observed)
        .unwrap_err();
    assert_eq!(error, "permission_denied: stale browser registration");
    assert_eq!(
        handler
            .authenticate_browser_registration(&pin)
            .await
            .unwrap_err(),
        "permission_denied: browser artifact mismatch"
    );
    let replacement_pin = binding(&env, &replacement_wat);
    let current = handler
        .authenticate_browser_registration(&replacement_pin)
        .await
        .unwrap();
    assert_eq!(current.revision(), second.tip);
    assert_eq!(current.code_generation(), 2);
    handler
        .share_service(&env.coglet)
        .unwrap()
        .lock()
        .unwrap()
        .check_browser_registration(&current)
        .unwrap();
    let stale = env.bundle(3, Some(&first.tip), &[]);
    let refused = env.push(&stale).await;
    assert_eq!(refused["result"]["state"], "failed", "{refused}");
    assert_eq!(refused["result"]["error"]["code"], "conflict", "{refused}");
    let after = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&replacement_pin)
        .await
        .unwrap();
    assert_eq!(after.revision(), second.tip);
    assert_eq!(after.code_generation(), 2);
}
