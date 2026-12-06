//! Real in-process producer + retained original deploy; gate authority is fixture
//! only. Seeded router burns exercise allocation; corrupted receiver floors refuse.
use coglet_hub::{
    Kernel, Store,
    build::{BuildRequest, Builder, Profile, SignRequest},
    kernel::{
        promotion::{
            PromotionCaller, TicketLink,
            local_applied::{AppliedBinding, AppliedClient},
        },
        saga::Executor,
    },
};
use coglet_proto::{authority::Scope, wire};
use coglet_runtime::DeviceHandler;
use rusqlite::params;
#[path = "../support/installed_admission_authority.rs"]
mod manifest_authority;
use serde_json::json;
use std::{path::Path, sync::Arc};

pub async fn exercise(
    k: &Kernel,
    root: &Path,
    fixture: &Path,
    uid: u32,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
) {
    let recipe = &executor.recipes[0];
    let target = &recipe.target.coglet;
    let hub = executor.key.public();
    let actor = format!("hub:{hub}");
    let reader = Scope {
        actor: actor.clone(),
        ticket: None,
    };
    let basis = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    let client = AppliedClient::new(AppliedBinding {
        socket: fixture.join("producer"),
        producer_uid: uid,
        principal: "m3-consumer".into(),
        actor: actor.clone(),
        target: target.clone(),
        ticket: None,
        generation: basis.applied_generation(),
        commit: basis.tree().into(),
        executable_sha256: basis.applied()["executable_sha256"]
            .as_str()
            .unwrap()
            .into(),
        router: hub.to_string(),
    })
    .unwrap();
    if std::env::var_os(super::managed_restart::CHILD_ENV).is_some() {
        let original = client.attest().await.unwrap();
        let enabled = super::emergency_native::raw(
            &fixture.join("producer"), &reader.actor, target, "enable_output_lease",
            json!({"generation":original.result()["generation"],"commit":original.result()["commit"],
                "executable_sha256":original.result()["executable_sha256"],
                "daemon_instance":original.daemon_instance()}),
        ).await;
        assert_eq!(
            enabled["ok"], true,
            "arm original stop before patch: {enabled}"
        );
    }
    k.adopt_initial_promotion(uid, &"01".repeat(16), client)
        .await
        .unwrap();
    let base = basis.tree().to_owned();
    let live = basis.applied_generation();
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let receiver = rusqlite::Connection::open(fixture.join("device.db")).unwrap();
    // An unwitnessed receiver watermark is corruption, NEVER a usable floor.
    // Preserve this negative control rather than inventing matching receipts.
    assert_eq!(
        receiver
            .query_row("SELECT count(*) FROM proto_patch_watermarks", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        receiver
            .execute(
                "INSERT INTO proto_patch_watermarks VALUES(?1,?2,'50')",
                params![hub.to_string(), target]
            )
            .unwrap(),
        1
    );
    assert!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .is_err()
    );
    assert_eq!(
        receiver
            .execute(
                "DELETE FROM proto_patch_watermarks WHERE hub=?1 AND target=?2",
                params![hub.to_string(), target]
            )
            .unwrap(),
        1
    );
    assert_eq!(
        handler
            .installed_patch_basis(target, &reader)
            .await
            .unwrap()
            .receiver_high_water(),
        live
    );
    k.bind_policy_registry(target, "application", "repo:fixture")
        .await
        .unwrap();
    let revision = "a1".repeat(16);
    let policy = json!({"version":"0.1","status":"DRAFT","coglet":target,"revision":revision,
        "control_role":"application","human_approval":false,
        "gates":[{"kind":"journal_replay","suite":"fixture","max_age_ms":100}],
        "probation":{"window_ms":1000,"health_interval_ms":10,"health_timeout_ms":100,
            "max_consecutive_failures":2,"max_step_failures":3,"max_budget_violations":1}});
    k.install_policy(wire::encode(&policy).unwrap(), None)
        .await
        .unwrap();
    let caller = PromotionCaller {
        actor,
        ticket: None,
    };
    let manifest = std::fs::read(recipe.target.source_root.join("manifest.json")).unwrap();
    let mut installed_target = recipe.target.clone();
    let installed_wat = if std::env::var_os(super::managed_restart::CHILD_ENV).is_some() {
        // Real replacement guest; leave the initial R3 source/profile unchanged
        // so its installed-signing refusal remains an independent control.
        installed_target.source_root = fixture.join("source13");
        std::fs::create_dir(&installed_target.source_root).unwrap();
        let wat = super::managed_restart::guest_wat("replacement-wasm-generation-13");
        std::fs::write(installed_target.source_root.join("guest.wat"), &wat).unwrap();
        std::fs::write(
            installed_target.source_root.join("manifest.json"),
            &manifest,
        )
        .unwrap();
        wat
    } else {
        super::WAT.into()
    };
    let installed_hash = super::hash(&wat::parse_str(&installed_wat).unwrap());
    let profile = Profile::integer_wat(
        "installed-fixture",
        super::hash(installed_wat.as_bytes()),
        super::hash(&manifest),
        installed_hash.clone(),
    );
    let request = BuildRequest {
        source_tree: super::source_tree(&installed_target.source_root),
        profile_id: "installed-fixture".into(),
    };
    let builder = Builder::new(installed_target, profile).unwrap();
    let compiled = builder.compile(&request).unwrap();
    let candidate = compiled.code_revision().unwrap();
    let manifest = Arc::new(
        handler
            .admit_installed_patch(
                handler
                    .installed_patch_basis(target, &reader)
                    .await
                    .unwrap(),
                compiled.code_files().unwrap(),
            )
            .await
            .unwrap(),
    );
    let authority = Arc::new(manifest_authority::WithManifest {
        inner: Arc::new(super::initial_native::FixtureAuthority {
            installed: true,
            wasm: installed_hash.clone(),
        }),
        manifest: manifest.clone(),
    });
    let proposed = json!({"version":"0.1","op":"propose","correlation_id":"b0".repeat(16),"coglet":target,
        "candidate":candidate,"base":base,"expected_generation":live,"policy_revision":revision,
        "gates":[{"kind":"journal_replay","suite":"fixture","candidate":candidate,"base":base,
            "policy_revision":revision,"checked_at_ms":10,"status":"passed","evidence_ref":"fixture:gate"}]});
    let proposed = wire::decode(
        &k.promotion_request(
            caller.clone(),
            wire::encode(&proposed).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    let mut promote = json!({"version":"0.1","op":"promote","correlation_id":"b1".repeat(16),"coglet":target,
        "proposal_id":proposed["result"]["proposal_id"],"expected_generation":live});
    let counts = || -> (i64, i64, i64) {
        (
            db.query_row(
                "SELECT count(*) FROM promotion_signing_reservations",
                [],
                |r| r.get(0),
            )
            .unwrap(),
            db.query_row(
                "SELECT count(*) FROM promotion_installed_bases_v1",
                [],
                |r| r.get(0),
            )
            .unwrap(),
            db.query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
                .unwrap(),
        )
    };
    let before = counts();
    let mut wrong = caller.clone();
    wrong.ticket = Some(TicketLink {
        ticket_id: "11".repeat(16),
        revision: 1,
        evidence_ref: "fixture:ticket".into(),
    });
    assert!(
        k.promotion_request_installed(
            wrong,
            wire::encode(&promote).unwrap(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(counts(), before, "wrong reader must not burn");
    let mut wrong_actor = caller.clone();
    wrong_actor.actor = format!("hub:{}", iroh::SecretKey::generate().public());
    assert!(
        k.promotion_request_installed(
            wrong_actor,
            wire::encode(&promote).unwrap(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(counts(), before);
    let no_clock = Kernel::open(root, hub, Arc::new(|| None)).unwrap();
    assert!(
        no_clock
            .promotion_request_installed(
                caller.clone(),
                wire::encode(&promote).unwrap(),
                handler
                    .installed_patch_basis(target, &reader)
                    .await
                    .unwrap(),
                authority.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(
        counts(),
        before,
        "missing trusted clock cannot burn a basis"
    );
    // Same tree, different generation is ABA, not the adopted basis.
    db.execute(
        "UPDATE promotion_state SET generation=?1 WHERE target=?2",
        params![(live + 1).to_string(), target],
    )
    .unwrap();
    assert!(
        k.promotion_request_installed(
            caller.clone(),
            wire::encode(&promote).unwrap(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(counts(), before);
    db.execute(
        "UPDATE promotion_state SET generation=?1 WHERE target=?2",
        params![live.to_string(), target],
    )
    .unwrap();
    // Required audit write failure rolls back the burn AND basis together.
    db.execute_batch("CREATE TRIGGER test_installed_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(
        k.promotion_request_installed(
            caller.clone(),
            wire::encode(&promote).unwrap(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone()
        )
        .await
        .is_err()
    );
    assert_eq!(counts(), before);
    db.execute_batch("DROP TRIGGER test_installed_audit")
        .unwrap();
    // Overflow must refuse, never wrap/sign; use a distinct ID for the retained
    // rejection receipt. The exact next valid attempt remains possible.
    db.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,?2)",
        params![target, u64::MAX.to_string()],
    )
    .unwrap();
    promote["correlation_id"] = json!("b2".repeat(16));
    let exhausted = wire::decode(
        &k.promotion_request_installed(
            caller.clone(),
            wire::encode(&promote).unwrap(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(exhausted["ok"], false);
    assert_eq!(counts().0, 0);
    db.execute(
        "UPDATE promotion_signing_watermarks SET generation='10' WHERE target=?1",
        [target],
    )
    .unwrap();
    // Two independently opened Kernels must serialize distinct burns. Their
    // fixture build identity deliberately mismatches the original proposal, so
    // admission refuses AFTER reservation without advancing the live state.
    let other = Kernel::open(root, hub, Arc::new(|| Some(super::NOW))).unwrap();
    let mismatch = Arc::new(manifest_authority::WithManifest {
        inner: Arc::new(super::initial_native::FixtureAuthority {
            installed: false,
            wasm: "00".repeat(32),
        }),
        manifest,
    });
    let mut a = promote.clone();
    a["correlation_id"] = json!("b4".repeat(16));
    let mut b = promote.clone();
    b["correlation_id"] = json!("b5".repeat(16));
    let first = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    let second = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        k.promotion_request_installed(
            caller.clone(),
            wire::encode(&a).unwrap(),
            first,
            mismatch.clone()
        ),
        other.promotion_request_installed(
            caller.clone(),
            wire::encode(&b).unwrap(),
            second,
            mismatch
        )
    );
    assert_eq!(wire::decode(&a.unwrap()).unwrap()["ok"], false);
    assert_eq!(wire::decode(&b.unwrap()).unwrap()["ok"], false);
    let mut statement = db
        .prepare("SELECT generation FROM promotion_signing_reservations ORDER BY generation")
        .unwrap();
    let generations: Vec<String> = statement
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        generations,
        vec!["11", "12"],
        "independent concurrent reservations burn distinct values"
    );
    drop(statement);
    promote["correlation_id"] = json!("b3".repeat(16));
    let input = wire::encode(&promote).unwrap();
    let admitted = k
        .promotion_request_installed(
            caller.clone(),
            input.clone(),
            handler
                .installed_patch_basis(target, &reader)
                .await
                .unwrap(),
            authority.clone(),
        )
        .await
        .unwrap();
    assert_eq!(wire::decode(&admitted).unwrap()["ok"], true);
    let (operation, generation): (String, String) = db
        .query_row(
            "SELECT operation_id,generation FROM promotion_signing_reservations WHERE request_id=?1",
            ["b3".repeat(16)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        generation, "13",
        "receiver and concurrent router burns are both exceeded"
    );
    let before_retry = counts();
    let reopened = Kernel::open(root, hub, Arc::new(|| Some(super::NOW))).unwrap();
    assert_eq!(
        reopened
            .promotion_request_installed(
                caller,
                input,
                handler
                    .installed_patch_basis(target, &reader)
                    .await
                    .unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
        admitted
    );
    assert_eq!(
        counts(),
        before_retry,
        "lost-reply retry is read-only despite activating state"
    );
    for sql in [
        "UPDATE promotion_installed_bases_v1 SET floor='0'",
        "DELETE FROM promotion_installed_bases_v1",
        "INSERT OR REPLACE INTO promotion_installed_bases_v1 SELECT * FROM promotion_installed_bases_v1",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let retained = store.installed_promotion_snapshot(&operation).unwrap();
    assert_eq!(retained.snapshot().files, *basis.files());
    assert_eq!(retained.snapshot().generation_high_water, live);
    assert_eq!(retained.generation(), 13);
    let sign = SignRequest {
        uid,
        operation_id: operation,
        delegation_id: recipe.delegation.id.clone(),
        base: Some(base),
        generation: 13,
    };
    let hub_authority = coglet_proto::authority::Authority::open(root.join("kernel.db")).unwrap();
    assert!(
        builder
            .compile(&request)
            .unwrap()
            .sign_reserved_installed_and_retain(
                &mut store,
                &sign,
                &recipe.delegation,
                &executor.key,
                &hub_authority,
                || Some(super::NOW)
            )
            .is_err(),
        "a retained basis is not a dispatch signing claim"
    );
    let signer = Arc::new(InstalledSigner {
        builder,
        request,
        r3_builder: Builder::new(recipe.target.clone(), recipe.profile.clone()).unwrap(),
        r3_request: BuildRequest {
            source_tree: super::source_tree(&recipe.target.source_root),
            profile_id: serde_json::to_value(&recipe.profile).unwrap()["id"]
                .as_str()
                .unwrap()
                .into(),
        },
        sign: sign.clone(),
        delegation: recipe.delegation.clone(),
        key: executor.key.clone(),
        root: root.into(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let result = k
        .dispatch_promotion(
            target,
            &sign.operation_id,
            session.clone(),
            authority.clone(),
            signer.clone(),
        )
        .await
        .unwrap_or_else(|e| {
            panic!(
                "dispatch {e:?}; signer calls {}",
                signer.calls.load(std::sync::atomic::Ordering::SeqCst)
            )
        });
    assert_eq!(result["type"], "reply", "{result}");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut result = result;
    while result["result"]["state"] == "queued" {
        assert!(tokio::time::Instant::now() < deadline, "{result}");
        tokio::task::yield_now().await;
        result = k
            .dispatch_promotion(
                target,
                &sign.operation_id,
                session.clone(),
                authority.clone(),
                signer.clone(),
            )
            .await
            .unwrap();
    }
    assert_eq!(result["result"]["state"], "applied", "{result}");
    assert_eq!(signer.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let artifact = store
        .build_artifact(uid, &sign.operation_id)
        .unwrap()
        .unwrap();
    let patch = coglet_proto::manage_patch::Patch::decode(&artifact.patch).unwrap();
    assert_eq!(patch.value()["base"], sign.base.as_deref().unwrap());
    assert_eq!(patch.value()["generation"], 13);
    // Exact retained bytes survive reopen; no receipt or applied acceptance is
    // fabricated for this signed differential component.
    let reloaded = Store::open(root.join("kernel.db"))
        .unwrap()
        .build_artifact(uid, &sign.operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(artifact.patch, reloaded.patch);
    let applied = AppliedClient::new(AppliedBinding {
        socket: fixture.join("producer"),
        producer_uid: uid,
        principal: "m3-consumer".into(),
        actor: reader.actor.clone(),
        target: target.clone(),
        ticket: None,
        generation: 13,
        commit: artifact.signed["revision"].as_str().unwrap().into(),
        executable_sha256: installed_hash,
        router: hub.to_string(),
    })
    .unwrap()
    .attest()
    .await
    .unwrap();
    assert_eq!(applied.result()["code"]["operation_id"], sign.operation_id);
    assert_eq!(
        applied.result()["code"]["scope"],
        json!({"actor":reader.actor,"method":"manage.patch"})
    );
    assert_eq!(applied.result()["generation"], 13);
    // Real producer limitation, not a healthy-stable qualification: an
    // installed code revision permanently revokes this daemon's output gate.
    // A managed restart/lease handoff remains necessary before real probation.
    let enabled = super::emergency_native::raw(
        &fixture.join("producer"),
        &reader.actor,
        target,
        "enable_output_lease",
        json!({"generation":13,"commit":applied.result()["commit"],
            "executable_sha256":applied.result()["executable_sha256"],
            "daemon_instance":applied.daemon_instance()}),
    )
    .await;
    assert_eq!(enabled["ok"], false, "{enabled}");
    assert_eq!(enabled["error"]["code"], "permission_denied", "{enabled}");
    let subsequent = handler
        .installed_patch_basis(target, &reader)
        .await
        .unwrap();
    assert_eq!(subsequent.applied(), applied.result());
    if std::env::var_os(super::managed_restart::CHILD_ENV).is_some() {
        std::fs::write(
            fixture.join("handoff-applied.json"),
            serde_json::to_vec(&json!({
                "applied":applied.result(), "daemon":applied.daemon_instance(),
                "operation":sign.operation_id, "patch":hex::encode(&artifact.patch)
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

struct InstalledSigner {
    builder: Builder,
    request: BuildRequest,
    r3_builder: Builder,
    r3_request: BuildRequest,
    sign: SignRequest,
    delegation: coglet_hub::build::Delegation,
    key: iroh::SecretKey,
    root: std::path::PathBuf,
    calls: std::sync::atomic::AtomicUsize,
}
impl coglet_hub::kernel::promotion::PromotionBoundary for InstalledSigner {
    fn prepare(
        &self,
        binding: &coglet_hub::kernel::promotion::GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<coglet_hub::kernel::promotion::BoundaryIntent> {
        assert_eq!(
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert_eq!(generation, self.sign.generation);
        assert_eq!(binding.base, self.sign.base);
        let mut store = Store::open(self.root.join("kernel.db"))?;
        let retained = store.installed_promotion_snapshot(&self.sign.operation_id)?;
        let authority = coglet_proto::authority::Authority::open(self.root.join("kernel.db"))?;
        assert!(
            matches!(
                self.r3_builder
                    .compile(&self.r3_request)?
                    .sign_reserved_installed_and_retain(
                        &mut store,
                        &self.sign,
                        &self.delegation,
                        &self.key,
                        &authority,
                        || Some(super::NOW)
                    ),
                Err(coglet_hub::Error::Denied)
            ),
            "initial R3 proof must not authorize installed R3"
        );
        assert!(
            store
                .build_artifact(self.sign.uid, &self.sign.operation_id)?
                .is_none()
        );
        let artifact = self
            .builder
            .compile(&self.request)?
            .sign_reserved_installed_and_retain(
                &mut store,
                &self.sign,
                &self.delegation,
                &self.key,
                &authority,
                || Some(super::NOW),
            )?;
        Ok(coglet_hub::kernel::promotion::BoundaryIntent {
            sha256: super::hash(&artifact.patch),
            patch: artifact.patch,
            base_files: retained.snapshot().files.clone(),
        })
    }
}
