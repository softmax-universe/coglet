use super::*;
pub(super) struct JoinedSigner {
    pub(super) root: std::path::PathBuf,
    pub(super) key: SecretKey,
    pub(super) builder: coglet_hub::build::Builder,
    pub(super) source: std::path::PathBuf,
    pub(super) operation: String,
    pub(super) calls: AtomicUsize,
    pub(super) fail_restore: bool,
}
impl PromotionBoundary for JoinedSigner {
    fn prepare_restore(
        &self,
        binding: &GateBinding,
        generation: u64,
        sign: Box<dyn FnOnce(&SecretKey) -> coglet_hub::Result<()> + '_>,
    ) -> coglet_hub::Result<()> {
        if self.fail_restore && std::env::var_os("COGLET_TEST_RESTORE_KILL_READY").is_some() {
            return self.prepare(binding, generation).map(|_| ());
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_restore {
            // Complete hub revocation during preparation, before actual key use.
            Authority::open(self.root.join("kernel.db"))?
                .revoke_delegation(self.key.public(), &binding.coglet)?;
        }
        let result = sign(&self.key);
        if self.fail_restore {
            assert!(
                matches!(result, Err(coglet_hub::Error::Denied)),
                "revocation must refuse at eligibility, not timeout: {result:?}"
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
