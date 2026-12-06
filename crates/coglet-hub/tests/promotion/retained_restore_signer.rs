use super::*;
pub(super) struct JoinedSigner {
    pub(super) root: std::path::PathBuf,
    pub(super) key: SecretKey,
    pub(super) restore_key: coglet_hub::kernel::promotion::RestoreSigningKey,
    pub(super) builder: coglet_hub::build::Builder,
    pub(super) source: std::path::PathBuf,
    pub(super) operation: String,
    pub(super) calls: AtomicUsize,
    pub(super) fail_restore: bool,
    pub(super) replace_policy: bool,
    pub(super) barrier_committed: std::sync::atomic::AtomicBool,
    pub(super) callback_refused: std::sync::atomic::AtomicBool,
}
impl PromotionBoundary for JoinedSigner {
    fn prepare_restore(
        &self,
        binding: &GateBinding,
        generation: u64,
        sign: coglet_hub::kernel::promotion::RestoreSignOnce<'_>,
    ) -> coglet_hub::Result<()> {
        if self.fail_restore && std::env::var_os("COGLET_TEST_RESTORE_KILL_READY").is_some() {
            return self.prepare(binding, generation).map(|_| ());
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_restore {
            // Independent writer crosses an explicit barrier after preparation
            // begins and commits revocation before the Kernel key callback. If
            // prepare holds the sole Store writer, this cannot complete in time.
            let (release, ready) = std::sync::mpsc::sync_channel(0);
            let (done, committed) = std::sync::mpsc::sync_channel(0);
            let root = self.root.clone();
            let hub = self.key.public();
            let target = binding.coglet.clone();
            let replace_policy = self.replace_policy;
            std::thread::scope(|scope| -> coglet_hub::Result<()> {
                let writer = scope.spawn(move || {
                    ready.recv().unwrap();
                    let result = if replace_policy {
                        fault_current_policy(&root, &target)
                    } else {
                        (|| -> coglet_hub::Result<()> {
                            Authority::open(root.join("kernel.db"))?
                                .revoke_delegation(hub, &target)?;
                            Ok(())
                        })()
                    };
                    done.send(result).unwrap();
                });
                release.send(()).unwrap();
                committed
                    .recv_timeout(Duration::from_secs(2))
                    .expect("independent mutation must finish before key invocation")
                    .expect("independent mutation must actually commit, not fail before the signing callback");
                writer.join().unwrap();
                Ok(())
            })?;
            self.barrier_committed.store(true, Ordering::SeqCst);
        }
        let result = sign(&self.restore_key);
        if self.fail_restore {
            assert!(
                matches!(result, Err(coglet_hub::Error::Denied)),
                "pre-signer mutation must refuse at eligibility, not timeout: {result:?}"
            );
            self.callback_refused.store(true, Ordering::SeqCst);
            eprintln!(
                "restore pre-signer barrier: independent {} committed; Kernel signing callback refused Denied",
                if self.replace_policy {
                    "fault-injected current-policy change"
                } else {
                    "delegation revocation"
                }
            );
        }
        result
    }
    fn prepare(
        &self,
        binding: &GateBinding,
        generation: u64,
    ) -> coglet_hub::Result<BoundaryIntent> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut store = coglet_hub::Store::open(self.root.join("kernel.db"))?;
        if generation == 14 {
            let retained = store.installed_promotion_snapshot(&self.operation)?;
            let compiled = self.builder.compile(&coglet_hub::build::BuildRequest {
                source_tree: source_tree(&self.source),
                profile_id: "successor-fixture".into(),
            })?;
            let db = rusqlite::Connection::open(self.root.join("kernel.db"))?;
            let registration: String = db.query_row(
                "SELECT config FROM registry WHERE target=?1",
                [&binding.coglet],
                |r| r.get(0),
            )?;
            let registration: Value = serde_json::from_str(&registration)?;
            let delegation = Delegation {
                id: "fixture".into(),
                signed: registration["delegation"].clone(),
            };
            let artifact = compiled.sign_reserved_installed_and_retain(
                &mut store,
                &coglet_hub::build::SignRequest {
                    uid: unsafe { libc::geteuid() },
                    operation_id: self.operation.clone(),
                    delegation_id: "fixture".into(),
                    base: binding.base.clone(),
                    generation,
                },
                &delegation,
                &self.key,
                &Authority::open(self.root.join("kernel.db"))?,
                || Some(NOW),
            )?;
            return Ok(BoundaryIntent {
                sha256: hash(&artifact.patch),
                patch: artifact.patch,
                base_files: retained.snapshot().files.clone(),
            });
        }
        let retained = store.restore_signing_snapshot(&binding.coglet, generation)?;
        if self.fail_restore {
            if let Some(ready) = std::env::var_os("COGLET_TEST_RESTORE_KILL_READY") {
                std::fs::write(ready, self.root.parent().unwrap().to_str().unwrap()).unwrap();
                // A real parent SIGKILL cuts the committed reservation before any
                // signature. Never synthesize process-death success in this child.
                loop {
                    std::thread::park();
                }
            }
            return Err(coglet_hub::Error::Unavailable);
        }
        assert_eq!(retained.generation, 15);
        assert_eq!(
            binding.base.as_deref(),
            Some(
                coglet_proto::manage_patch::code_tree_hash(&retained.base_files)
                    .unwrap()
                    .as_str()
            )
        );
        Ok(sign_delta(
            &self.key,
            binding,
            generation,
            &retained.base_files,
            &retained.files,
        ))
    }
}
// Deliberate DB fault, NOT an operator-policy installation: the real install API
// correctly refuses replacement during rollback_required. This independent writer
// tests the signing cut against changed current policy after reservation.
fn fault_current_policy(root: &Path, target: &str) -> coglet_hub::Result<()> {
    let mut db = rusqlite::Connection::open(root.join("kernel.db"))?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (revision, bytes): (String, Vec<u8>) = tx.query_row(
        "SELECT c.revision,p.document FROM policy_current c JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision WHERE c.target=?1",
        [target], |r| Ok((r.get(0)?,r.get(1)?)))?;
    let mut policy = coglet_proto::wire::decode(&bytes).unwrap();
    let next = "ee".repeat(16);
    policy["revision"] = json!(next);
    tx.execute(
        "INSERT INTO policy_revisions VALUES(?1,?2,?3,?4)",
        rusqlite::params![
            target,
            next,
            coglet_proto::wire::encode(&policy).unwrap(),
            revision
        ],
    )?;
    assert_eq!(
        tx.execute(
            "UPDATE policy_current SET revision=?2 WHERE target=?1",
            rusqlite::params![target, next]
        )?,
        1
    );
    tx.commit()?;
    Ok(())
}

fn sign_delta(
    key: &SecretKey,
    binding: &GateBinding,
    generation: u64,
    base: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> BoundaryIntent {
    let mut edits: Vec<Value> = files
        .iter()
        .filter(|(p, b)| base.get(*p) != Some(*b))
        .map(|(p, b)| json!({"path":p,"bytes":b}))
        .collect();
    edits.extend(
        base.keys()
            .filter(|p| !files.contains_key(*p))
            .map(|p| json!({"path":p})),
    );
    let mut value = json!({"revision":binding.candidate,"generation":generation,"base":binding.base,"files":edits,"signature":"0".repeat(128)});
    let patch = coglet_proto::manage_patch::Patch::from_value(value.clone()).unwrap();
    value["signature"] = json!(hex::encode(
        key.sign(
            &patch
                .preimage(&key.public().to_string(), &binding.coglet)
                .unwrap()
        )
        .to_bytes()
    ));
    let patch = coglet_proto::wire::encode(&value).unwrap();
    BoundaryIntent {
        sha256: hash(&patch),
        patch,
        base_files: base.clone(),
    }
}
