//! Genuine historical artifacts locally provisioned for recovery only. No old
//! wire is restored. These are handler/WAL authentication tests, not daemon or
//! native guest execution proofs (those have separate acceptance tests).
#![cfg(target_os = "linux")]
use super::*;
use crate::{cbor, execution::ReceiptScope};
use iroh::SecretKey;
use std::process::Command;
#[path = "installed_profile_tests.rs"]
mod installed_profile_tests;

struct Fixture {
    dir: tempfile::TempDir,
    router: SecretKey,
    target: String,
    handler: DeviceHandler,
}

fn git(path: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new("/usr/bin/git")
        .current_dir(path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Recovery test")
        .env("GIT_COMMITTER_NAME", "Recovery test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// Lib-only Cargo tests do not build package binaries. Build this exact source
/// once, offline and locked, and consume Cargo's artifact receipt rather than a
/// stale adjacent executable. Cargo releases its build lock before running tests;
/// this prerequisite completes before any artifact validation begins.
fn validator_path() -> PathBuf {
    static VALIDATOR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let mut args = vec!["build", "--offline", "--locked", "-p", "coglet-runtime"];
            if cfg!(feature = "native-engine") {
                args.extend(["--features", "native-engine"]);
            }
            args.extend([
                "--bin",
                "coglet-runtime-git-validator",
                "--message-format=json",
            ]);
            let output = Command::new(env!("CARGO"))
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(args)
                .output()
                .expect("build real isolated validator");
            assert!(
                output.status.success(),
                "validator build failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .find(|message| {
                    message["reason"] == "compiler-artifact"
                        && message["target"]["name"] == "coglet-runtime-git-validator"
                        && message["executable"].is_string()
                })
                .map(|message| PathBuf::from(message["executable"].as_str().unwrap()))
                .expect("Cargo must identify the exact validator executable")
        })
        .clone()
}

impl Fixture {
    fn new() -> Self {
        Self::with_profile(ContractProfile::Surface01)
    }

    fn with_profile(profile: ContractProfile) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let router = SecretKey::from_bytes(&[171; 32]);
        let device = SecretKey::from_bytes(&[172; 32]);
        let target = format!("coglet:{}", SecretKey::from_bytes(&[173; 32]).public());
        let config = DeviceConfig {
            hub: router.public(),
            device: device.public(),
            wal_root: dir.path().join("wal"),
            quarantine: dir.path().join("quarantine"),
            catalog: if profile == ContractProfile::Surface02 {
                json!([{"events":[],"reads":["softmax.app.read"],"actions":[],"exclusive":[]}])
            } else {
                json!([])
            },
            grants: json!({"coglet":target,"operations":if profile == ContractProfile::Surface02 {vec!["softmax.app.read"]} else {vec![]},"resources":[]}),
            kill_switch: None,
            targets: BTreeMap::from([(
                target.clone(),
                TargetPin {
                    contract_profile: profile,
                    trusted_extension_catalog: None,
                    trusted_extension_catalogs: None,
                    gateway_origin: None,
                    trace_archive: None,
                    manage: ManageLimits::default(),
                    grant_generation: 7,
                    delegation_generation: 9,
                    native_schedule: None,
                },
            )]),
            adapter: None,
            profile: None,
        };
        let validator = validator_path();
        let handler = DeviceHandler::new(
            config,
            Authority::open(dir.path().join("authority.db")).unwrap(),
            validator,
            Arc::new(|| Some(10)),
        )
        .unwrap();
        Self {
            dir,
            router,
            target,
            handler,
        }
    }

    fn files(&self, generation: u64, current: bool) -> BTreeMap<String, String> {
        let wasm = wat::parse_str("(module (memory (export \"memory\") 1 2) (func (export \"abi_alloc\") (param i32) (result i32) i32.const 0) (func (export \"handle\") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))").unwrap();
        let mut manifest = json!({"version":"1.0","id":self.target,"subscriptions":[],
            "required_capabilities":[],"exclusive_outputs":[],
            "budgets":{"compute":10000,"compute_mode":"host_calls","memory_pages":2,
                "wall_time_us":2000000,"max_events":16,"host_bytes":65536}});
        if self.handler.pin(&self.target).unwrap().contract_profile == ContractProfile::Surface02 {
            manifest["required_capabilities"] = json!(["softmax.app.read"]);
        }
        let mut record = json!({"version":if current {"2.0"} else {"0.1"},
            "recipe_sha256":"11".repeat(32),"policy_sha256":"22".repeat(32),
            "transform_sha256":"33".repeat(32),"original_sha256":hex::encode(Sha256::digest(&wasm)),
            "rewritten_sha256":hex::encode(Sha256::digest(&wasm))});
        if current {
            record["source_tree"] = json!("ab".repeat(32));
        } else {
            record["source_commit"] = json!("ab".repeat(20));
        }
        BTreeMap::from([
            (
                "manifest.json".into(),
                hex::encode(serde_json::to_vec(&manifest).unwrap()),
            ),
            ("bin/step.wasm".into(), hex::encode(wasm)),
            (
                "build/provenance.cbor".into(),
                hex::encode(cbor(&record).unwrap()),
            ),
            ("revision.txt".into(), hex::encode(generation.to_string())),
        ])
    }

    fn historical(&self, n: u64, old: Option<&str>) -> Value {
        let work = self.dir.path().join(format!("artifact-{n}"));
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--initial-branch=hub"]);
        for (path, bytes) in self.files(n, false) {
            let path = work.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, hex::decode(bytes).unwrap()).unwrap();
        }
        git(&work, &["add", "."]);
        git(&work, &["commit", "-m", "historical code"]);
        let tip = String::from_utf8(git(&work, &["rev-parse", "HEAD"]))
            .unwrap()
            .trim()
            .to_owned();
        let archive = git(&work, &["archive", "--format=tar", "HEAD"]);
        git(
            &work,
            &["bundle", "create", "transfer.bundle", "refs/heads/hub"],
        );
        let bytes = std::fs::read(work.join("transfer.bundle")).unwrap();
        let statement = json!({"purpose":"hub-ref","hub":self.router.public().to_string(),
            "coglet":self.target,"ref":"refs/heads/hub","old":old,"new":tip,
            "archive_sha256":hex::encode(Sha256::digest(archive)),"generation":n});
        let signed = self.sign_ref(statement);
        // Local historical artifact provision, NOT a current admission claim.
        rusqlite::Connection::open(self.dir.path().join("authority.db")).unwrap().execute(
            "INSERT INTO proto_ref_audit(hub,coglet,ref,mode,signed,peer,actor,ticket,grant_generation,delegation_generation,accepted_at,bundle) VALUES(?1,?2,'refs/heads/hub','authoritative',?3,?1,'local',NULL,'7','9','10',?4)",
            rusqlite::params![self.router.public().to_string(), self.target, serde_json::to_string(&signed).unwrap(), bytes]).unwrap();
        signed
    }
    fn sign_ref(&self, statement: Value) -> Value {
        let preimage = coglet_proto::signing::preimage("hub-ref", &statement).unwrap();
        json!({"signer":self.router.public().to_string(),"statement":statement,
            "signature":hex::encode(self.router.sign(&preimage).to_bytes())})
    }
    fn patch_revision(&self, service: &RuntimeService, n: u64) -> CodeRevision {
        let (_, base, _) = service.managed_patch_basis().unwrap();
        let files = self.files(n, true);
        let mut patch = json!({"base":base,"revision":code_tree_hash(&files).unwrap(),
            "generation":n,"signature":"00".repeat(64),"files":files.iter().map(|(p,b)|json!({"path":p,"bytes":b})).collect::<Vec<_>>()});
        let preimage = Patch::from_value(patch.clone())
            .unwrap()
            .preimage(&self.router.public().to_string(), &self.target)
            .unwrap();
        patch["signature"] = json!(hex::encode(self.router.sign(&preimage).to_bytes()));
        CodeRevision::from_patch(
            setup_from_files(
                &files,
                &self.target,
                self.handler.pin(&self.target).unwrap().contract_profile,
            )
            .unwrap(),
            patch,
            self.router.public().to_string(),
            format!("{n:032x}"),
            format!("{n:064x}"),
            ReceiptScope {
                actor: "local".into(),
                ticket: None,
                method: "manage.patch".into(),
            },
        )
    }

    async fn seed(&self, legacy_successor: bool) -> (Value, Value) {
        // A selected installed root can have non-null old and generation > 1.
        let root = self.historical(5, Some(&"aa".repeat(20)));
        let setup = self
            .handler
            .historical_code(&self.target, &root)
            .await
            .unwrap();
        let service = self.handler.open_service(&self.target, &setup).unwrap();
        let mut locked = service.lock().unwrap();
        locked
            .managed_install(&json!({"initial":root}), &"01".repeat(16))
            .unwrap();
        if legacy_successor {
            let signed = self.historical(6, root["statement"]["new"].as_str());
            // Actual artifact was independently built above; retained setup
            // projection is independently constructed from those exact files.
            let setup = setup_from_files(
                &self.files(6, false),
                &self.target,
                self.handler.pin(&self.target).unwrap().contract_profile,
            )
            .unwrap();
            let revision = CodeRevision {
                setup,
                signed_ref: signed,
                patch: None,
                router: None,
                target: None,
                operation_id: format!("{:032x}", 6),
                intent: format!("{:064x}", 6),
                scope: ReceiptScope {
                    actor: "local".into(),
                    ticket: None,
                    method: crate::retired_method::RetiredMethod::CodePush
                        .as_str()
                        .into(),
                },
            };
            locked
                .complete_code_revision(&revision, &|| Ok(10))
                .unwrap();
        }
        for n in [7, 8] {
            let revision = self.patch_revision(&locked, n);
            locked
                .complete_code_revision(&revision, &|| Ok(10))
                .unwrap();
        }
        (
            locked.managed_code_history().unwrap(),
            locked.managed_status(),
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genuine_historical_roots_and_successors_recover_through_current_patches() {
    for intermediate in [false, true] {
        let f = Fixture::new();
        let (history, status) = f.seed(intermediate).await;
        let (_, setup, active) = f.handler.recover_setup(&f.target).await.unwrap().unwrap();
        assert_eq!(active["revision"], status["live_tree"]);
        assert_eq!(status["generation"], 8);
        assert_eq!(code_projection(&setup).unwrap(), f.files(8, true));
        let config = f.handler.config().clone();
        let validator = f.handler.inner.validator.clone();
        let wal = f.handler.wal(&f.target);
        let bytes = std::fs::read(&wal).unwrap();
        drop(f.handler);
        let handler = DeviceHandler::new(
            config,
            Authority::open(f.dir.path().join("authority.db")).unwrap(),
            validator,
            Arc::new(|| Some(10)),
        )
        .unwrap();
        handler.recover_running().await.unwrap();
        handler.recover_setup(&f.target).await.unwrap().unwrap();
        let service = handler.share_service(&f.target).unwrap();
        assert_eq!(
            service.lock().unwrap().managed_code_history().unwrap(),
            history
        );
        assert_eq!(service.lock().unwrap().managed_status(), status);
        assert_eq!(
            std::fs::read(wal).unwrap(),
            bytes,
            "authentication does not rewrite historical WAL"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwritten_historical_root_and_intermediate_must_still_authenticate() {
    let f = Fixture::new();
    let (history, _) = f.seed(true).await;
    for root in [true, false] {
        let mut bad = history.clone();
        let setup = if root {
            &mut bad["root"]
        } else {
            &mut bad["revisions"][0]["setup"]
        };
        // Later patches overwrite this path: final live files alone cannot see it.
        setup["initial_files"]["/code/revision.txt"] =
            json!(hex::encode("forged and later overwritten"));
        assert_eq!(
            f.handler
                .authenticate_code_history(&f.target, &bad)
                .await
                .unwrap_err(),
            "retained code differs from authenticated artifact"
        );
    }
    for root in [true, false] {
        let mut bad = history.clone();
        let signed = if root {
            &mut bad["identity"]["initial"]
        } else {
            &mut bad["revisions"][0]["signed_ref"]
        };
        signed["signature"] = json!("00".repeat(64));
        assert!(
            f.handler
                .authenticate_code_history(&f.target, &bad)
                .await
                .is_err()
        );
    }
    let mut bad = history.clone();
    let mut statement = bad["revisions"][0]["signed_ref"]["statement"].clone();
    statement["old"] = json!("bb".repeat(20));
    bad["revisions"][0]["signed_ref"] = f.sign_ref(statement);
    assert_eq!(
        f.handler
            .authenticate_code_history(&f.target, &bad)
            .await
            .unwrap_err(),
        "invalid historical code predecessor"
    );
    for index in [0, 1] {
        let signed = if index == 0 {
            &history["identity"]["initial"]
        } else {
            &history["revisions"][0]["signed_ref"]
        };
        let db = rusqlite::Connection::open(f.dir.path().join("authority.db")).unwrap();
        let raw = serde_json::to_string(signed).unwrap();
        let original: Vec<u8> = db
            .query_row(
                "SELECT bundle FROM proto_ref_audit WHERE signed=?1",
                [&raw],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE proto_ref_audit SET bundle=X'00' WHERE signed=?1",
            [&raw],
        )
        .unwrap();
        assert!(
            f.handler.recover_setup(&f.target).await.is_err(),
            "tampered artifact {index}"
        );
        db.execute(
            "UPDATE proto_ref_audit SET bundle=?1 WHERE signed=?2",
            rusqlite::params![original, raw],
        )
        .unwrap();
    }
    f.handler.recover_setup(&f.target).await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_history_during_real_artifact_validation_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.seed(true).await;
    let marker = f.dir.path().join("validating");
    let release = f.dir.path().join("release");
    let wrapper = f.dir.path().join("validator-barrier");
    let validator = validator_path();
    // Test-local rendezvous before the REAL bounded validator. No verdict or
    // artifact bytes are synthesized; exec preserves its original arguments.
    std::fs::write(&wrapper, format!(
        "#!/bin/sh\n: > {marker:?}\nn=0\nwhile [ ! -f {release:?} ]; do\n n=$((n+1))\n [ $n -lt 1000 ] || exit 22\n /bin/sleep 0.01\ndone\nexec {validator:?} \"$@\"\n"
    )).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let handler = DeviceHandler::new(
        f.handler.config().clone(),
        Authority::open(f.dir.path().join("authority.db")).unwrap(),
        wrapper,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let service = f.handler.share_service(&f.target).unwrap();
    handler
        .inner
        .services
        .lock()
        .unwrap()
        .insert(f.target.clone(), service.clone());
    let recovering = {
        let handler = handler.clone();
        let target = f.target.clone();
        tokio::spawn(async move { handler.recover_setup(&target).await })
    };
    let waiting = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !marker.is_file() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    if waiting.is_err() {
        std::fs::write(&release, b"release").unwrap();
        panic!("real artifact validation rendezvous not observed");
    }
    {
        let mut locked = service.lock().unwrap();
        let revision = f.patch_revision(&locked, 9);
        locked
            .complete_code_revision(&revision, &|| Ok(10))
            .unwrap();
    }
    std::fs::write(&release, b"release").unwrap();
    assert_eq!(
        recovering.await.unwrap().unwrap_err(),
        "installed code changed during recovery validation"
    );
    assert_eq!(service.lock().unwrap().managed_status()["generation"], 9);
    f.handler.recover_setup(&f.target).await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_history_refuses_wrong_pins_missing_artifacts_and_patch_ambiguity() {
    let f = Fixture::new();
    let (history, _) = f.seed(true).await;
    for field in ["hub", "coglet"] {
        let mut bad = history.clone();
        let mut statement = bad["revisions"][0]["signed_ref"]["statement"].clone();
        statement[field] = if field == "hub" {
            json!(SecretKey::from_bytes(&[174; 32]).public().to_string())
        } else {
            json!(format!(
                "coglet:{}",
                SecretKey::from_bytes(&[174; 32]).public()
            ))
        };
        bad["revisions"][0]["signed_ref"] = f.sign_ref(statement);
        assert_eq!(
            f.handler
                .authenticate_code_history(&f.target, &bad)
                .await
                .unwrap_err(),
            "invalid historical code signature"
        );
    }
    for change in [
        "base",
        "generation",
        "router",
        "target",
        "signed_ref",
        "late_legacy",
    ] {
        let mut bad = history.clone();
        match change {
            "base" | "generation" => {
                let mut patch = bad["revisions"][1]["patch"].clone();
                patch[change] = if change == "base" {
                    json!("00".repeat(32))
                } else {
                    json!(6)
                };
                let preimage = Patch::from_value(patch.clone())
                    .unwrap()
                    .preimage(&f.router.public().to_string(), &f.target)
                    .unwrap();
                patch["signature"] = json!(hex::encode(f.router.sign(&preimage).to_bytes()));
                bad["revisions"][1]["patch"] = patch;
            }
            "router" => {
                bad["revisions"][1]["router"] =
                    json!(SecretKey::from_bytes(&[174; 32]).public().to_string())
            }
            "target" => bad["revisions"][1]["target"] = json!("wrong target"),
            "signed_ref" => {
                bad["revisions"][1]["signed_ref"] = history["revisions"][0]["signed_ref"].clone()
            }
            _ => {
                let mut late = history["revisions"][0].clone();
                late["signed_ref"]["statement"]["generation"] = json!(9);
                bad["revisions"].as_array_mut().unwrap().push(late);
            }
        }
        assert!(
            f.handler
                .authenticate_code_history(&f.target, &bad)
                .await
                .is_err(),
            "{change}"
        );
    }
    // Valid signatures are not evidence of a retained installed artifact.
    let db = rusqlite::Connection::open(f.dir.path().join("authority.db")).unwrap();
    let raw = serde_json::to_string(&history["revisions"][0]["signed_ref"]).unwrap();
    db.execute("DELETE FROM proto_ref_audit WHERE signed=?1", [&raw])
        .unwrap();
    assert!(f.handler.recover_setup(&f.target).await.is_err());
}
