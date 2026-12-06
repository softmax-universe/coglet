//! Receiver-owned admission witnesses with real signed installed patch custody.
//! No native guest evaluation or semantic private-state inference is claimed.
use super::*;
use coglet_runtime::{InstalledManifestAdmission, InstalledPatchBasis};

async fn installed(seed: u8) -> Env {
    let mut env = Env::new(seed, Options::receipts()).await.unwrap();
    let initial = env.bundle(1, None, &[("payload", b"A")]);
    assert_eq!(env.push(&initial).await["result"]["state"], "applied");
    assert_eq!(
        env.install(&initial.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    env
}
async fn basis(env: &Env) -> InstalledPatchBasis {
    env.handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(
            &env.coglet,
            &Scope {
                actor: env.actor.clone(),
                ticket: Some(env.ticket.clone()),
            },
        )
        .await
        .unwrap()
}
fn manifest(files: &BTreeMap<String, String>) -> Value {
    serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap()
}
fn set_manifest(files: &mut BTreeMap<String, String>, value: &Value) {
    files.insert(
        "manifest.json".into(),
        hex::encode(serde_json::to_vec(value).unwrap()),
    );
}
async fn admit(env: &Env, files: BTreeMap<String, String>) -> InstalledManifestAdmission {
    env.handler
        .as_ref()
        .unwrap()
        .admit_installed_patch(basis(env).await, files)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_original_admission_fresh_check_is_read_only_and_not_a_lease() {
    let env = installed(215).await;
    let original = basis(&env).await;
    let mut files = original.files().clone();
    files.insert("qualification-marker".into(), hex::encode(b"new effect"));
    let witness = Arc::new(admit(&env, files.clone()).await);
    let shared = Arc::clone(&witness);
    let (one, two) = tokio::join!(
        witness.check_current_for_new_effect(),
        shared.check_current_for_new_effect()
    );
    one.unwrap();
    two.unwrap();
    assert!(Arc::ptr_eq(&witness, &shared));
    assert_eq!(Arc::strong_count(&witness), 2);
    let after = basis(&env).await;
    assert!(witness.matches_observation(&after, &files));
    assert_eq!(after.applied(), original.applied());
    assert_eq!(after.files(), original.files());
    assert_eq!(after.receiver_high_water(), original.receiver_high_water());

    // A successful check did not create a lease. Neither shared owner can use
    // the old check to bypass a subsequent genuine authority revocation.
    Authority::open(env.root.join("authority.sqlite"))
        .unwrap()
        .revoke_peer(env.hub.id())
        .unwrap();
    assert!(witness.matches_observation(&original, &files));
    let first = witness.check_current_for_new_effect().await.unwrap_err();
    let second = shared.check_current_for_new_effect().await.unwrap_err();
    assert_eq!(first, second);
    assert!(witness.matches_observation(&original, &files));
    assert_eq!(witness.files(), &files);
    assert_eq!(witness.basis().applied(), original.applied());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_original_admission_cannot_refresh_after_real_aba() {
    let mut env = installed(216).await;
    let original = basis(&env).await;
    let files = original.files().clone();
    let witness = Arc::new(admit(&env, files.clone()).await);
    witness.check_current_for_new_effect().await.unwrap();
    let changed = env.bundle(2, Some(original.tree()), &[("payload", b"B")]);
    assert_eq!(env.push(&changed).await["result"]["state"], "applied");
    assert_eq!(
        witness.check_current_for_new_effect().await.unwrap_err(),
        "conflict"
    );
    let back = env.bundle(3, Some(&changed.tip), &[("payload", b"A")]);
    assert_eq!(back.tip, original.tree());
    assert_eq!(env.push(&back).await["result"]["state"], "applied");
    let after = basis(&env).await;
    assert_eq!(after.tree(), original.tree());
    assert_eq!(after.files(), original.files());
    assert_ne!(after.applied_generation(), original.applied_generation());
    assert_eq!(
        witness.check_current_for_new_effect().await.unwrap_err(),
        "conflict"
    );
    assert!(!witness.matches_observation(&after, &files));
    assert_eq!(witness.basis().applied(), original.applied());
    assert_eq!(witness.basis().applied_generation(), 1);
    assert_eq!(basis(&env).await.applied(), after.applied());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_original_admission_does_not_retain_or_repin_retired_receiver() {
    let mut env = installed(217).await;
    let original = basis(&env).await;
    let files = original.files().clone();
    let witness = Arc::new(admit(&env, files.clone()).await);
    let shared = Arc::clone(&witness);
    assert!(!original.original_receiver_retired());
    assert!(!witness.basis().original_receiver_retired());
    witness.check_current_for_new_effect().await.unwrap();
    let wal = env.retire_handler().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !original.original_receiver_retired() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(witness.basis().original_receiver_retired());
    // This independently obtains actual exclusive WAL custody even while two
    // immutable admission owners survive; neither retains a receiver/service.
    drop(coglet_runtime::DurableStore::open(&wal).unwrap());
    assert_eq!(
        witness.check_current_for_new_effect().await.unwrap_err(),
        "conflict"
    );
    env.reopen_handler(true).await;
    let reopened = basis(&env).await;
    assert!(
        original.original_receiver_retired(),
        "equal replacement cannot resurrect original lifetime"
    );
    assert!(!reopened.original_receiver_retired());
    assert_eq!(reopened.applied(), original.applied());
    assert_eq!(reopened.files(), original.files());
    assert_eq!(
        shared.check_current_for_new_effect().await.unwrap_err(),
        "conflict"
    );
    assert!(!witness.matches_observation(&reopened, &files));
    // A genuinely new receiver observation is distinct; no mutation or transfer
    // of the original admission, native authority, reports or gate occurs.
    let fresh = Arc::new(admit(&env, files).await);
    fresh.check_current_for_new_effect().await.unwrap();
    assert!(!Arc::ptr_eq(&witness, &fresh));
    assert_eq!(witness.basis().applied(), original.applied());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_original_admission_cancelled_waiter_retains_bounded_work() {
    let env = installed(218).await;
    let original = basis(&env).await;
    let witness = Arc::new(admit(&env, original.files().clone()).await);
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    *env.trap.lock().unwrap() = Some((
        env.reads.load(Ordering::SeqCst) + 1,
        Box::new(move || {
            let _ = started.send(());
            held.recv_timeout(Duration::from_secs(10)).unwrap();
        }),
    ));
    let shared = Arc::clone(&witness);
    let waiter = tokio::spawn(async move { shared.check_current_for_new_effect().await });
    tokio::time::timeout(Duration::from_secs(5), ready)
        .await
        .unwrap()
        .unwrap();
    // The waiter and the bounded closure each hold the original Arc, in
    // addition to this observer. The closure may still be queued: a receiver
    // recovery worker could own this clock barrier. This proves cancellation
    // retains bounded work, NOT that this check already upgraded the receiver.
    tokio::time::timeout(Duration::from_secs(5), async {
        while Arc::strong_count(&witness) < 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert_eq!(Arc::strong_count(&witness), 2);
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while Arc::strong_count(&witness) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Cancellation did not refresh, replace, sign or stage the candidate. The
    // original observation remains unchanged after the abandoned read finishes.
    let after = basis(&env).await;
    assert!(witness.matches_observation(&after, original.files()));
    assert_eq!(after.applied(), original.applied());
    assert_eq!(after.receiver_high_water(), original.receiver_high_water());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_exact_observation_is_not_a_lease() {
    let env = installed(210).await;
    let observed = basis(&env).await;
    let mut files = observed.files().clone();
    files.insert(
        "qualification-marker".into(),
        hex::encode(b"distinct candidate"),
    );
    let witness = admit(&env, files.clone()).await;
    assert_eq!(
        witness.tree(),
        coglet_proto::manage_patch::code_tree_hash(&files).unwrap()
    );
    assert_ne!(witness.tree(), observed.tree());
    assert!(witness.matches_observation(&observed, &files));
    assert_eq!(witness.basis().applied(), observed.applied());
    assert_eq!(witness.files(), &files);
    let mut swapped = files.clone();
    swapped.insert("qualification-marker".into(), "00".into());
    assert!(!witness.matches_observation(&observed, &swapped));
    let witness = env
        .handler
        .as_ref()
        .unwrap()
        .revalidate_installed_patch(witness)
        .await
        .unwrap();
    assert!(witness.matches_observation(&observed, &files));
    // Observation matching deliberately says nothing about later authority.
    Authority::open(env.root.join("authority.sqlite"))
        .unwrap()
        .revoke_peer(env.hub.id())
        .unwrap();
    assert!(witness.matches_observation(&observed, &files));
    assert!(
        env.handler
            .as_ref()
            .unwrap()
            .revalidate_installed_patch(witness)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_rejects_real_ungranted_capability_subscription_and_resource() {
    let mut env = installed(211).await;
    env.retire_handler().await;
    env.config.catalog = json!([{"events":["fixture.changed"],"reads":["fixture.read"],
        "actions":[],"exclusive":["fixture.output"]}]);
    env.reopen_handler(true).await;
    let original = basis(&env).await;
    let base = original.files().clone();
    // All three names are in the trusted catalog, but NONE is granted to the
    // actual guest. The manage.patch reader's generation remains unchanged.
    for (field, name) in [
        ("required_capabilities", "fixture.read"),
        ("subscriptions", "fixture.changed"),
        ("exclusive_outputs", "fixture.output"),
    ] {
        let mut files = base.clone();
        let mut m = manifest(&files);
        m[field] = json!([name]);
        set_manifest(&mut files, &m);
        coglet_proto::manage_code::validate_code(&files, coglet_runtime::MAX_CODE_BYTES).unwrap();
        let observed = basis(&env).await;
        assert_eq!(observed.grant_generation(), original.grant_generation());
        assert_eq!(
            env.handler
                .as_ref()
                .unwrap()
                .admit_installed_patch(observed, files)
                .await
                .unwrap_err(),
            "invalid_argument"
        );
    }
    let after = basis(&env).await;
    assert_eq!(after.applied(), original.applied());
    assert_eq!(after.files(), original.files());
    assert_eq!(after.receiver_high_water(), original.receiver_high_water());
    // Provisioning guest capabilities is a NEW immutable receiver configuration;
    // its own newly observed witness succeeds. No old observation is repinned.
    env.retire_handler().await;
    env.config.grants["operations"] = json!(["fixture.changed", "fixture.read"]);
    env.config.grants["resources"] = json!(["fixture.output"]);
    env.reopen_handler(true).await;
    let mut files = base;
    let mut m = manifest(&files);
    m["required_capabilities"] = json!(["fixture.read"]);
    m["subscriptions"] = json!(["fixture.changed"]);
    m["exclusive_outputs"] = json!(["fixture.output"]);
    set_manifest(&mut files, &m);
    let admitted = admit(&env, files.clone()).await;
    assert!(admitted.matches_observation(admitted.basis(), &files));
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .admit_installed_patch(original, files)
            .await
            .unwrap_err(),
        "conflict"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_aba_scope_and_receiver_retirement_refuse() {
    let mut env = installed(212).await;
    let first = basis(&env).await;
    let files = first.files().clone();
    let witness = admit(&env, files.clone()).await;
    let wrong_scope = env
        .handler
        .as_ref()
        .unwrap()
        .installed_patch_basis(
            &env.coglet,
            &Scope {
                actor: env.actor.clone(),
                ticket: None,
            },
        )
        .await
        .unwrap();
    assert!(!witness.matches_observation(&wrong_scope, &files));
    let changed = env.bundle(2, Some(first.tree()), &[("payload", b"B")]);
    assert_eq!(env.push(&changed).await["result"]["state"], "applied");
    let back = env.bundle(3, Some(&changed.tip), &[("payload", b"A")]);
    assert_eq!(back.tip, first.tree());
    assert_eq!(env.push(&back).await["result"]["state"], "applied");
    let third = basis(&env).await;
    assert_eq!(third.files(), first.files());
    assert!(!witness.matches_observation(&third, &files));
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .admit_installed_patch(first, files.clone())
            .await
            .unwrap_err(),
        "conflict"
    );
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .revalidate_installed_patch(witness)
            .await
            .unwrap_err(),
        "conflict"
    );
    let witness = admit(&env, files.clone()).await;
    let before_restart = basis(&env).await;
    env.retire_handler().await; // Witness owns no handler/service/WAL.
    assert!(!witness.matches_observation(&before_restart, &files));
    env.reopen_handler(true).await;
    let reopened = basis(&env).await;
    assert_eq!(reopened.applied(), before_restart.applied());
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .admit_installed_patch(before_restart, files)
            .await
            .unwrap_err(),
        "conflict"
    );
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .revalidate_installed_patch(witness)
            .await
            .unwrap_err(),
        "conflict"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_refuses_invalid_code_and_bounds_before_hash_copy() {
    let env = installed(213).await;
    let original = basis(&env).await;
    for mutate in 0..4 {
        let mut files = original.files().clone();
        match mutate {
            0 => {
                files.insert("../escape".into(), "00".into());
            }
            1 => {
                files.insert("bin/step.wasm".into(), "00".into());
            }
            2 => {
                files.insert("x".repeat(4097), "00".into());
            }
            _ => {
                files.insert(
                    "oversize".into(),
                    "00".repeat(coglet_runtime::MAX_CODE_BYTES),
                );
            }
        }
        assert!(
            env.handler
                .as_ref()
                .unwrap()
                .admit_installed_patch(basis(&env).await, files)
                .await
                .is_err()
        );
    }
    let after = basis(&env).await;
    assert_eq!(after.applied(), original.applied());
    assert_eq!(after.receiver_high_water(), original.receiver_high_water());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_manifest_uses_adapter_guest_policy_not_global_grants() {
    let mut env = installed(214).await;
    env.retire_handler().await;
    env.config.catalog =
        json!([{"events":[],"reads":["fixture.read"],"actions":[],"exclusive":[]}]);
    env.config.grants["operations"] = json!(["fixture.read"]);
    let binding = env.root.join("admission-binding.json");
    std::fs::write(
        &binding,
        serde_json::to_vec(&json!({
            "surface":format!("surface:{}", "ab".repeat(32)), "permitted_coglets":[env.coglet]
        }))
        .unwrap(),
    )
    .unwrap();
    let socket_parent = env.root.join("s");
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&socket_parent)
        .unwrap();
    let handler = DeviceHandler::new_with_adapters(
        env.config.clone(),
        Authority::open(env.root.join("authority.sqlite")).unwrap(),
        validator_path(),
        clock_fn(&env.clock, &env.reads, &env.trap),
        vec![coglet_runtime::AdapterConfig {
            socket: socket_parent.join("a"),
            binding,
            uid: unsafe { libc::geteuid() },
            coglet: env.coglet.clone(),
            grants: Some(json!({"coglet":env.coglet,"operations":[],"resources":[]})),
        }],
    )
    .unwrap();
    // No adapter listener/start is needed. Only the immutable guest policy is
    // selected; the existing signed receiver history still authenticates.
    env.serve = tokio::spawn(serve(env.device_session.clone(), handler.clone()));
    env.handler = Some(handler);
    let observed = basis(&env).await;
    let mut files = observed.files().clone();
    let mut m = manifest(&files);
    m["required_capabilities"] = json!(["fixture.read"]);
    set_manifest(&mut files, &m);
    coglet_runtime::admit_manifest(&m, &env.config.catalog, &env.config.grants).unwrap();
    assert_eq!(
        env.handler
            .as_ref()
            .unwrap()
            .admit_installed_patch(observed, files)
            .await
            .unwrap_err(),
        "invalid_argument"
    );
}
