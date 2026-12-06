//! Passing compiled-world evidence is not a live receiver capability grant.
//! Independent original receiver configurations; no code substitution/regrant.
use super::*;
use coglet_hub::build::operator::{BuildScope, OperatorAuthority};
use coglet_hub::kernel::promotion::PromotionAuthority;

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    receiver_root: &Path,
    handler: &DeviceHandler,
    operator: &Operator,
    peer: &tokio::net::UnixStream,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    scope: &BuildScope,
    files: &BTreeMap<String, String>,
    authority: Arc<OperatorAuthority>,
    boundary: &Arc<CrashBoundary>,
    label: &str,
    mode: u8,
) {
    assert!(matches!(mode, 25 | 26));
    let missing = if mode == 25 {
        "sim.gridbot_move"
    } else {
        "sim.gridbot_state"
    };
    let guest_pins: Value = serde_json::from_slice(
        &std::fs::read(receiver_root.join("original-guest-pins.json")).unwrap(),
    )
    .unwrap();
    assert!(
        !guest_pins["operations"]
            .as_array()
            .unwrap()
            .contains(&json!(missing))
    );
    let catalog_field = if mode == 25 { "actions" } else { "events" };
    assert!(
        guest_pins["catalog"][0][catalog_field]
            .as_array()
            .unwrap()
            .contains(&json!(missing)),
        "known catalog capability, genuinely ungranted"
    );
    let binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: scope.wasm_sha256.clone(),
    };
    // Genuine compiled source + protected native world + independent replay have
    // already passed for these EXACT files. No altered manifest/report/binding.
    assert_eq!(authority.reports().count(), 2);
    for report in authority.reports() {
        assert_eq!(report.status, "passed");
        coglet_hub::kernel::promotion::GateAuthority::verify(&*authority, report, &binding)
            .unwrap();
    }
    let built = authority.built_candidate(&binding).unwrap();
    authority.compatibility(&binding, &built).unwrap();
    authority
        .executable_policy(&binding, &built, files)
        .unwrap();
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    let field = if mode == 25 {
        "required_capabilities"
    } else {
        "subscriptions"
    };
    assert!(
        manifest[field]
            .as_array()
            .unwrap()
            .contains(&json!(missing))
    );
    assert_eq!(
        coglet_proto::manage_patch::code_tree_hash(files).unwrap(),
        scope.candidate
    );

    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let receiver = rusqlite::Connection::open(receiver_root.join("device.db")).unwrap();
    let before_receiver = admission_atomic::custody(&receiver);
    let before_hub = admission_atomic::custody(&db);
    let before_requests = boundary.requests.lock().unwrap().clone();
    let basis = operator.installed_basis(peer, handler).await.unwrap();
    assert_eq!(basis.applied(), original);
    let grant_generation = basis.grant_generation();
    let delegation_generation = basis.delegation_generation();
    let floor = basis.receiver_high_water();
    let original_files = basis.files().clone();
    let result = handler.admit_installed_patch(basis, files.clone()).await;
    let refusal = result.as_ref().err().cloned();
    // Preserve the original result before assertions, including unexpected Ok.
    let evidence =
        std::env::var_os("COGLET_M3_EVIDENCE_DIR").map(|p| std::path::PathBuf::from(p).join(label));
    if let Some(directory) = &evidence {
        std::fs::create_dir_all(directory).unwrap();
        std::fs::write(
            directory.join("receiver-admission-result.json"),
            serde_json::to_vec(&json!({
                "missing":missing,"result":refusal,"unexpected_admission":result.is_ok(),
                "scope":scope,"manifest":manifest,"reviewed_files":files,
            }))
            .unwrap(),
        )
        .unwrap();
    }
    assert_eq!(refusal.as_deref(), Some("invalid_argument"), "{result:?}");
    assert_eq!(admission_atomic::custody(&receiver), before_receiver);
    assert_eq!(admission_atomic::custody(&db), before_hub);
    assert_eq!(*boundary.requests.lock().unwrap(), before_requests);
    assert!(matches!(
        authority.installed_manifest(&binding),
        Err(coglet_hub::Error::Denied)
    ));

    // Policy proposal admission is deliberately not receiver admission/activation.
    // The authentic passing evidence can be proposed, but cannot create a NEW
    // installed command without the original receiver-created manifest witness.
    let proposed = coglet_proto::wire::decode(
        &kernel
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(proposal).unwrap(),
                authority.clone(),
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(proposed["ok"], true, "{proposed}");
    let promote = json!({"version":"0.1","op":"promote","correlation_id":"d7".repeat(16),
        "coglet":scope.coglet,"proposal_id":proposed["result"]["proposal_id"],
        "expected_generation":original["generation"]});
    let before_promote = admission_atomic::custody(&db);
    let result = kernel
        .promotion_request_installed(
            caller.clone(),
            coglet_proto::wire::encode(&promote).unwrap(),
            operator.installed_basis(peer, handler).await.unwrap(),
            authority.clone(),
        )
        .await;
    if let Some(directory) = &evidence {
        std::fs::write(
            directory.join("installed-refusal-result.txt"),
            format!("{result:?}"),
        )
        .unwrap();
    }
    assert!(
        matches!(result, Err(coglet_hub::Error::Denied)),
        "{result:?}"
    );
    // Refusal occurs in reservation preflight BEFORE a generation can be burned.
    // This path returns an API error, not a fabricated audited rejection receipt.
    assert_eq!(admission_atomic::custody(&db), before_promote);
    assert_eq!(admission_atomic::custody(&receiver), before_receiver);
    assert_eq!(*boundary.requests.lock().unwrap(), before_requests);
    let after = handler
        .installed_patch_basis(&scope.coglet, reader)
        .await
        .unwrap();
    assert_eq!(after.applied(), original);
    assert_eq!(after.files(), &original_files);
    assert_eq!(after.grant_generation(), grant_generation);
    assert_eq!(after.delegation_generation(), delegation_generation);
    assert_eq!(after.receiver_high_water(), floor);
    for table in [
        "promotion_signing_reservations",
        "promotion_unsigned_intents_v1",
        "promotion_outbox",
        "promotion_dispatch_attempts",
        "promotion_dispatch_signing_v1",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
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
    let (generation, live, state): (String, String, String) = db
        .query_row(
            "SELECT generation,live_commit,state FROM promotion_state WHERE target=?1",
            [&scope.coglet],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        generation,
        original["generation"].as_u64().unwrap().to_string()
    );
    assert_eq!(live, original["commit"].as_str().unwrap());
    assert_eq!(state, "proposed");
    if let Some(directory) = &evidence {
        std::fs::write(directory.join("guest-grants-control.json"), serde_json::to_vec(&json!({
            "missing":missing,"original_guest_pins":guest_pins,"original":original,"reports":authority.reports().collect::<Vec<_>>(),
            "proposal":proposal,"proposed":proposed,"promote":promote,
            "receiver_before":before_receiver,"receiver_after":admission_atomic::custody(&receiver),
            "hub_before_promote":before_promote,"hub_after_promote":admission_atomic::custody(&db),
            "requests_before":before_requests,"requests_after":*boundary.requests.lock().unwrap(),
            "grant_generation":grant_generation,"delegation_generation":delegation_generation,"receiver_floor":floor,
            "limitation":"native capability refusal under original immutable receiver guest grants; no state incompatibility, reverse pairing, six-gate acceptance or audited promote-rejection receipt claim",
        })).unwrap()).unwrap();
    }
    eprintln!(
        "native {label}: passing compiled world/replay cannot supply missing {missing}; no receiver movement, generation allocation, signing or dispatch"
    );
}
