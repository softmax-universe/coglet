//! Real protected compiled-world reports plus signed DEV Factory issuer.
//! This proves exact completion/admission composition, not a production Factory
//! process/UI, ticketed installed activation or the six-gate acceptance suite.
use super::*;
use coglet_hub::build::operator::{
    BuildScope, FactoryResult, OperatorAuthority, PendingFactoryEvaluation, sign_factory_result,
};
use coglet_hub::kernel::promotion::{GateKind, GateRequirement, TicketLink};

pub(super) fn complete(
    pending: PendingFactoryEvaluation,
    scope: &BuildScope,
    ticket: &TicketLink,
    proposal: &Value,
    label: &str,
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
            suite: "native-world-v1".into(),
            max_age_ms: 5000,
        }],
        human_approval: false,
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
