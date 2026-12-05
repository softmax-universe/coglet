//! Real protected compiled-world reports plus signed DEV Factory issuer.
//! Separate controls cover exact completion/admission and ticketed installed
//! activation, not a production Factory process/UI or the six-gate suite.
use super::*;
use coglet_hub::build::operator::{
    BuildScope, FactoryResult, OperatorAuthority, PendingFactoryEvaluation, sign_factory_result,
};
use coglet_hub::kernel::promotion::{GateKind, GateRequirement, TicketLink};

/// Test-owned protected provisioning of the EXISTING methods to one exact ticket.
/// No production grant, new method or permissive authorizer is introduced.
pub(super) fn provision_ticket_scope(
    root: &Path,
    fixture: &Path,
    handler: &DeviceHandler,
    executor: &Executor,
    session: &coglet_proto::transport::Session,
    reader: &Scope,
) {
    assert_eq!(reader.actor, format!("hub:{}", executor.key.public()));
    assert_eq!(reader.ticket.as_deref(), Some("f1".repeat(16).as_str()));
    for (path, peer) in [
        (root.join("kernel.db"), session.peer()),
        (fixture.join("device.db"), handler.config().hub),
    ] {
        let authority = Authority::open(path).unwrap();
        for method in ["manage.patch", "hub.status", "hub.receipt"] {
            authority
                .provision_scope(
                    peer,
                    reader,
                    &Grant {
                        method: method.into(),
                        target: Some(executor.recipes[0].target.coglet.clone()),
                        expires: NOW + 10000,
                        generation: 1,
                    },
                )
                .unwrap();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn applied(
    root: &Path,
    label: &str,
    caller: &PromotionCaller,
    proposal: &Value,
    operation: &str,
    applied: &Value,
    receipt: &Value,
    session: &coglet_proto::transport::Session,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let observed = super::admission_atomic::custody(&db);
    retain_ticketed(
        label,
        "ticketed-native-observed.json",
        &json!({
            "caller":caller,"proposal":proposal,"operation":operation,"applied":applied,
            "receipt":receipt,"custody":observed,
            "limitation":"raw observation retained before assertions; not an acceptance verdict"
        }),
    );
    let ticket = caller.ticket.as_ref().unwrap();
    assert_eq!(applied["code"]["scope"]["actor"], caller.actor);
    assert_eq!(applied["code"]["scope"]["ticket"], ticket.ticket_id);
    assert_eq!(applied["code"]["operation_id"], operation);
    assert_eq!(applied["receipt"], receipt["result"]);
    let winner: String = db
        .query_row(
            "SELECT request_id FROM promotion_signing_reservations WHERE operation_id=?1",
            [operation],
            |r| r.get(0),
        )
        .unwrap();
    for request in [
        proposal["correlation_id"].as_str().unwrap().to_owned(),
        winner,
    ] {
        let contexts: Vec<String> = db
            .prepare("SELECT context FROM promotion_receipts WHERE actor=?1 AND id=?2")
            .unwrap()
            .query_map(rusqlite::params![caller.actor, request], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            contexts.len(),
            1,
            "both admitted requests retain their exact caller"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&contexts[0]).unwrap(),
            json!(caller)
        );
    }
    let before = super::admission_atomic::custody(&db);
    let wrong = session.request(json!({"method":"hub.receipt","target":applied["target"],"correlation_id":"d4".repeat(16),
        "timeout_ms":10000,"context":{"actor":caller.actor},"params":{"operation_id":operation}})).await.unwrap();
    retain_ticketed(label, "foreign-scope-receipt.json", &wrong);
    assert_eq!(
        wrong["type"], "error",
        "another scope cannot recover this ticket's receipt: {wrong}"
    );
    // receipt.rs deliberately returns the same not_found for an inaccessible
    // original scope and a never-admitted ID; do not weaken that privacy rule.
    assert_eq!(wrong["error"]["code"], "not_found", "{wrong}");
    assert_eq!(super::admission_atomic::custody(&db), before);
    assert_eq!(
        super::admission_atomic::custody(
            &rusqlite::Connection::open(root.join("kernel.db")).unwrap()
        ),
        before
    );
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ticketed-native-applied.json"), serde_json::to_vec(&json!({
            "caller":caller,"proposal":proposal,"operation":operation,"applied":applied,"receipt":receipt,
            "foreign_scope_receipt":wrong,"custody":before,
            "limitation":"DEV protected Factory signer and authentic local scope; not production Factory worker/UI, native probation, Mac proof or six-gate acceptance"
        })).unwrap()).unwrap();
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn ceiling_refused(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    authority: Arc<OperatorAuthority>,
    label: &str,
    ceiling: u8,
    scope: &BuildScope,
    policy: &Value,
) {
    use coglet_hub::kernel::promotion::{Policy, PromotionAuthority};
    let mut binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: String::new(),
    };
    let built = authority.built_candidate(&binding).unwrap();
    binding.wasm_sha256 = built.wasm_sha256.clone();
    authority.compatibility(&binding, &built).unwrap();
    authority
        .authorize(caller, &scope.coglet, "propose")
        .unwrap();
    let now = authority.now_ms().unwrap();
    Policy::parse(policy, "application")
        .unwrap()
        .verify_reports(&proposal["gates"], &binding, now, authority.as_ref())
        .unwrap();
    assert!(
        authority
            .reports()
            .all(|r| now >= r.checked_at_ms && now - r.checked_at_ms < 5000)
    );
    let rules = authority
        .ticket(
            caller,
            &binding,
            caller.ticket.as_ref().unwrap(),
            proposal,
            &built,
        )
        .unwrap();
    assert_eq!(rules.human_approval, ceiling == 21);
    assert_eq!(rules.required.len(), 1);
    assert_eq!(
        rules.required[0].suite,
        if ceiling == 22 {
            "factory-extra-suite"
        } else {
            "native-world-v1"
        }
    );
    assert_eq!(policy["human_approval"], false);
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let retained = |db: &rusqlite::Connection| {
        super::admission_atomic::custody(db)
            .into_iter()
            .filter(|(t, _)| !matches!(t.as_str(), "audit" | "promotion_receipts"))
            .collect::<Vec<_>>()
    };
    let before = retained(&db);
    let reply = coglet_proto::wire::decode(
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
    // Keep the original outcome before any assertion can unwind the Store.
    retain_ticketed(
        label,
        "factory-ceiling-observed.json",
        &json!({"ceiling":ceiling,"request":proposal,"reply":reply,"caller":caller,"rules":{"required":rules.required,"human_approval":rules.human_approval}}),
    );
    let audit = super::policy_controls::rejected_record(
        &db,
        caller,
        proposal,
        &reply,
        original,
        "permission_denied",
    );
    assert_eq!(retained(&db), before);
    assert_eq!(
        retained(&rusqlite::Connection::open(root.join("kernel.db")).unwrap()),
        before
    );
    for table in [
        "promotion_proposals",
        "promotion_signing_reservations",
        "promotion_dispatch_signing_v1",
        "promotion_dispatch_attempts",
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
        handler
            .installed_patch_basis(&scope.coglet, reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    retain_ticketed(
        label,
        "factory-ceiling-refused.json",
        &json!({"ceiling":ceiling,"audit":audit,"request":proposal,"reply":reply,"caller":caller,
        "receiver":original,"custody_before":before,"custody_after":retained(&db),
        "limitation":"authentic DEV Factory ceiling over actual native reports; no human issuance, installed activation or production Factory worker/UI qualification"}),
    );
}

fn retain_ticketed(label: &str, name: &str, value: &Value) {
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), serde_json::to_vec(value).unwrap()).unwrap();
    }
}

pub(super) fn complete(
    pending: PendingFactoryEvaluation,
    scope: &BuildScope,
    ticket: &TicketLink,
    proposal: &Value,
    label: &str,
    ceiling: u8,
) -> OperatorAuthority {
    assert!(pending.reports().all(|r| r.status == "passed"));
    let key = ed25519_dalek::SigningKey::from_bytes(&[67; 32]);
    let result = FactoryResult {
        ticket: ticket.clone(),
        scope: scope.clone(),
        proposal_sha256: hash(&coglet_proto::wire::encode(proposal).unwrap()),
        epoch: 1,
        status: "done".into(),
        required: vec![GateRequirement {
            kind: GateKind::HeadlessGame,
            suite: if ceiling == 22 {
                "factory-extra-suite"
            } else {
                "native-world-v1"
            }
            .into(),
            max_age_ms: 5000,
        }],
        human_approval: ceiling == 21,
    };
    let raw = sign_factory_result(&key, result).unwrap();
    let authority = pending.with_factory_result(proposal, &raw).unwrap();
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("signed-factory-result.json"), raw).unwrap();
        std::fs::write(
            dir.join("factory-issuer.txt"),
            hex::encode(key.verifying_key().as_bytes()),
        )
        .unwrap();
        std::fs::write(
            dir.join("factory-exact-proposal.cbor"),
            coglet_proto::wire::encode(proposal).unwrap(),
        )
        .unwrap();
    }
    authority
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn refused(
    pending: PendingFactoryEvaluation,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    scope: &BuildScope,
    ticket: &TicketLink,
    proposal: &Value,
    mode: u8,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let mut changed = proposal.clone();
    if mode == 18 {
        changed["gates"][0]["checked_at_ms"] = json!(0);
    }
    let mut result = FactoryResult {
        ticket: ticket.clone(),
        scope: scope.clone(),
        proposal_sha256: hash(&coglet_proto::wire::encode(&changed).unwrap()),
        epoch: 1,
        status: "done".into(),
        required: vec![],
        human_approval: false,
    };
    match mode {
        13 | 18 => {}
        14 => result.status = "failed".into(),
        15 => result.scope.manifest_sha256 = "00".repeat(32),
        16 => result.proposal_sha256 = "00".repeat(32),
        17 => result.epoch = 2,
        _ => panic!("unknown Factory refusal mode"),
    }
    let key = ed25519_dalek::SigningKey::from_bytes(&[if mode == 13 { 68 } else { 67 }; 32]);
    let raw = sign_factory_result(&key, result).unwrap();
    assert!(matches!(
        pending.with_factory_result(&changed, &raw),
        Err(coglet_hub::Error::Denied)
    ));
    assert_eq!(
        super::admission_atomic::custody(&db),
        before,
        "attachment refusal must not mutate sole-Store custody"
    );
    let reopened = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    assert_eq!(super::admission_atomic::custody(&reopened), before);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1 WHERE report IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    for table in [
        "promotion_proposals",
        "promotion_signing_reservations",
        "promotion_dispatch_signing_v1",
        "promotion_dispatch_attempts",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        handler
            .installed_patch_basis(proposal["coglet"].as_str().unwrap(), reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("signed-factory-result.json"), raw).unwrap();
        std::fs::write(
            dir.join("factory-issuer.txt"),
            hex::encode(key.verifying_key().as_bytes()),
        )
        .unwrap();
        std::fs::write(dir.join("factory-attachment-refusal.json"),serde_json::to_vec(&json!({"request":changed,"original_reports":proposal["gates"],"mode":mode,"result":"permission_denied","receiver":original,"custody_unchanged":true,"signing_calls":0,"limitation":"DEV issuer; consuming attachment refusal, no Kernel admission receipt fabricated"})).unwrap()).unwrap();
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn changed_request_refuses(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    authority: Arc<OperatorAuthority>,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let mut changed = proposal.clone();
    changed["correlation_id"] = json!("d8".repeat(16));
    let response = coglet_proto::wire::decode(
        &kernel
            .promotion_request(
                caller.clone(),
                coglet_proto::wire::encode(&changed).unwrap(),
                authority,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    // Everything but the original correlation ID remains byte-for-byte exact;
    // the Factory digest, not stale/failing gates or CAS, causes this refusal.
    super::policy_controls::rejected_record(
        &db,
        caller,
        &changed,
        &response,
        original,
        "permission_denied",
    );
    let after = super::admission_atomic::custody(&db);
    assert_eq!(before.len(), after.len());
    for ((table, old), (other, new)) in before.iter().zip(&after) {
        assert_eq!(table, other);
        if !matches!(table.as_str(), "audit" | "promotion_receipts") {
            assert_eq!(old, new, "{table}");
        }
    }
    assert_eq!(
        handler
            .installed_patch_basis(proposal["coglet"].as_str().unwrap(), reader)
            .await
            .unwrap()
            .applied(),
        original
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn accepted(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    response: &Value,
    authority: Arc<OperatorAuthority>,
    label: &str,
) {
    assert_eq!(response["ok"], true);
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let (context, input): (String, Vec<u8>) = db
        .query_row(
            "SELECT context,input FROM promotion_proposals WHERE id=?1",
            [response["result"]["proposal_id"].as_str().unwrap()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&context).unwrap(),
        serde_json::to_value(caller).unwrap()
    );
    assert_eq!(input, coglet_proto::wire::encode(proposal).unwrap());
    let audit: Value = db
        .prepare("SELECT record FROM audit")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| serde_json::from_str::<Value>(&r.unwrap()).unwrap())
        .find(|r| r["correlation_id"] == proposal["correlation_id"])
        .unwrap();
    assert_eq!(audit["phase"], "admitted");
    assert_eq!(audit["before_commit"], audit["after_commit"]);
    assert!(
        audit["evidence_refs"]
            .as_array()
            .unwrap()
            .contains(&json!(caller.ticket.as_ref().unwrap().evidence_ref))
    );
    let repeat = coglet_proto::wire::decode(
        &kernel
            .promotion_request(caller.clone(), input, authority)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(&repeat, response);
    let reopen = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    assert_eq!(
        super::admission_atomic::custody(&db),
        super::admission_atomic::custody(&reopen)
    );
    for table in [
        "promotion_signing_reservations",
        "promotion_dispatch_signing_v1",
        "promotion_dispatch_attempts",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        handler
            .installed_patch_basis(proposal["coglet"].as_str().unwrap(), reader)
            .await
            .unwrap()
            .applied(),
        original
    );
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("factory-admission.json"),serde_json::to_vec(&json!({"caller":caller,"proposal":proposal,"response":response,"audit":audit,"receiver":original,"signing_calls":0,"limitation":"DEV issuer; admission only, no ticketed patch activation"})).unwrap()).unwrap();
    }
}
