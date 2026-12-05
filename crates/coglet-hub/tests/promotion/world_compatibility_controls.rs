//! Exact reviewed-code allowlist controls joined to genuine compiled-world authority.
//! These are substitution refusals, NOT a state-migration/transaction-undo proof.
use super::*;
use coglet_hub::build::operator::{BuildScope, OperatorAuthority};
use coglet_hub::kernel::promotion::PromotionAuthority;

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    authority: Arc<OperatorAuthority>,
    caller: &PromotionCaller,
    proposal: &Value,
    scope: &BuildScope,
    files: &BTreeMap<String, String>,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: scope.wasm_sha256.clone(),
    };
    let built = authority.built_candidate(&binding).unwrap();
    authority.compatibility(&binding, &built).unwrap();
    authority
        .executable_policy(&binding, &built, files)
        .unwrap();
    let reports = serde_json::to_value(authority.reports().collect::<Vec<_>>()).unwrap();
    let mut controls = Vec::new();
    for (index, mode) in ["capability-expansion", "state-migration-plan"]
        .into_iter()
        .enumerate()
    {
        let before_direct = super::admission_atomic::custody(&db);
        let mut changed = files.clone();
        if mode == "capability-expansion" {
            let mut manifest: Value =
                serde_json::from_slice(&hex::decode(&changed["manifest.json"]).unwrap()).unwrap();
            let capabilities = manifest["required_capabilities"].as_array_mut().unwrap();
            assert!(!capabilities.contains(&json!("filesystem.write")));
            capabilities.push(json!("filesystem.write"));
            changed.insert(
                "manifest.json".into(),
                hex::encode(serde_json::to_vec(&manifest).unwrap()),
            );
        } else {
            assert!(!changed.contains_key("state-migration.json"));
            changed.insert(
                "state-migration.json".into(),
                hex::encode(br#"{"requires_database_rollback":true,"from":1,"to":2}"#),
            );
        }
        assert_ne!(changed, *files);
        // Establish that refusal is the reviewed code-map boundary, not malformed
        // code framing. No replacement build/report is authenticated or evaluated.
        coglet_proto::manage_code::validate_code(&changed, 64 * 1024 * 1024).unwrap();
        assert!(matches!(
            authority.executable_policy(&binding, &built, &changed),
            Err(coglet_hub::Error::Denied)
        ));
        let changed_tree = coglet_proto::manage_patch::code_tree_hash(&changed).unwrap();
        assert_ne!(changed_tree, scope.candidate);
        let mut wrong_binding = binding.clone();
        wrong_binding.candidate = changed_tree.clone();
        // Rebinding the changed code's actual identity cannot transfer the original
        // authority either. This is identity/allowlist enforcement, not a semantic
        // claim that arbitrary database migrations can be detected automatically.
        assert!(matches!(
            authority.compatibility(&wrong_binding, &built),
            Err(coglet_hub::Error::Denied)
        ));
        assert_eq!(
            serde_json::to_value(authority.reports().collect::<Vec<_>>()).unwrap(),
            reports
        );
        assert_eq!(super::admission_atomic::custody(&db), before_direct);
        assert_eq!(
            handler
                .installed_patch_basis(&scope.coglet, reader)
                .await
                .unwrap()
                .applied(),
            original
        );
        let mut request = proposal.clone();
        request["correlation_id"] = json!(format!("d{index}").repeat(16));
        request["candidate"] = json!(changed_tree);
        let response = coglet_proto::wire::decode(
            &kernel
                .promotion_request(
                    caller.clone(),
                    coglet_proto::wire::encode(&request).unwrap(),
                    authority.clone(),
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let audit = super::policy_controls::rejected_record(
            &db,
            caller,
            &request,
            &response,
            original,
            "permission_denied",
        );
        let encode_binding = |b: &GateBinding| {
            json!({
                "coglet":b.coglet,"repo":b.repo,"candidate":b.candidate,"base":b.base,
                "policy_revision":b.policy_revision,"wasm_sha256":b.wasm_sha256,
            })
        };
        controls.push(json!({"request":request,"response":response,"audit":audit,"mode":mode,"changed_code":changed,"changed_tree":changed_tree,
            "original_binding":encode_binding(&binding),"changed_binding":encode_binding(&wrong_binding),"result":"permission_denied"}));
    }
    assert_eq!(
        handler
            .installed_patch_basis(&scope.coglet, reader)
            .await
            .unwrap()
            .applied(),
        original,
    );
    let reopened = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let after = super::admission_atomic::custody(&db);
    assert_eq!(super::admission_atomic::custody(&reopened), after);
    assert_eq!(before.len(), after.len());
    for ((table, old), (new_table, new)) in before.iter().zip(&after) {
        assert_eq!(table, new_table);
        if matches!(table.as_str(), "audit" | "promotion_receipts") {
            assert_eq!(new.len(), old.len() + 2);
            assert!(
                old.iter().all(|row| new.contains(row)),
                "old {table} custody changed"
            );
        } else {
            assert_eq!(new, old, "code refusal changed retained {table}");
        }
    }
    for table in [
        "promotion_unsigned_intents_v1",
        "promotion_outbox",
        "promotion_dispatch_attempts",
        "promotion_dispatch_signing_v1",
        "promotion_signing_reservations",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let directory = std::path::PathBuf::from(evidence).join(label);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("reviewed-code-compatibility.json"), serde_json::to_vec(&json!({
            "controls":controls,"original_code":files,"scope":scope,"built":{"wasm_sha256":built.wasm_sha256,"signature_ref":built.signature_ref},"reports":reports,"receiver":original,
            "limitation":"trusted-local exact reviewed-code allowlist refusal; no replacement native execution, semantic state migration inference, or private-data rollback claim"})).unwrap()).unwrap();
    }
    eprintln!(
        "native {label}: capability/migration code substitutions refused by original live authority; only exact rejection audit/receipts added, no signing or dispatch"
    );
}
