//! Actual compiled native approval success plus Kernel-fenced coarse revocation.
//! Human issuer keys here are development keys, not production UI qualification.
use super::*;
use coglet_hub::build::operator::{
    BuildScope, HumanApproval, OperatorAuthority, sign_human_approval,
};
use coglet_hub::kernel::promotion::PromotionAuthority;

pub(super) fn approve(
    authority: OperatorAuthority,
    key: &ed25519_dalek::SigningKey,
    actor: &str,
    scope: &BuildScope,
    label: &str,
) -> OperatorAuthority {
    let now = authority.now_ms().unwrap();
    let decision = HumanApproval {
        actor: actor.into(),
        ticket: None,
        scope: scope.clone(),
        proposal_request_id: "c2".repeat(16),
        approval_ref: "approval:native-human-decision".into(),
        evidence_ref: authority.report().evidence_ref.clone(),
        authority_id: "optimizer".into(),
        authority_instance: authority.human_approval_challenge().into(),
        epoch: 1,
        issued_at_ms: now,
        expires_at_ms: 60_100,
    };
    let signed = sign_human_approval(key, decision).unwrap();
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let path = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("signed-human-decision.json"), &signed).unwrap();
        std::fs::write(
            path.join("human-issuer.txt"),
            hex::encode(key.verifying_key().as_bytes()),
        )
        .unwrap();
    }
    authority.with_human_approval(&signed).unwrap()
}

fn no_signing(db: &rusqlite::Connection) {
    for table in [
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
}
async fn unchanged(handler: &DeviceHandler, reader: &Scope, target: &str, original: &Value) {
    assert_eq!(
        handler
            .installed_patch_basis(target, reader)
            .await
            .unwrap()
            .applied(),
        original
    );
}
fn retain(root: &Path, label: &str, value: Value) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    no_signing(&db);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM optimizer_native_evaluations_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let epoch: String = db
        .query_row(
            "SELECT generation FROM optimizer_authority_epochs_v1 WHERE id='optimizer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(epoch, "2");
    let reopen = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    assert_eq!(
        super::admission_atomic::custody(&reopen),
        super::admission_atomic::custody(&db)
    );
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let path = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("approval-revocation.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn revoke_before_promote(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    request: &Value,
    authority: Arc<OperatorAuthority>,
    operator: &Operator,
    peer: &tokio::net::UnixStream,
    epoch: Arc<AuthorityEpoch>,
    label: &str,
) {
    let basis = operator.installed_basis(peer, handler).await.unwrap();
    kernel.revoke_optimizer_authority(epoch).await.unwrap();
    assert!(authority.now_ms().is_err());
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let result = kernel
        .promotion_request_installed(
            caller.clone(),
            coglet_proto::wire::encode(request).unwrap(),
            basis,
            authority,
        )
        .await;
    // Generation reservation intentionally precedes authority admission. A
    // revoked authority can burn one value, never sign/dispatch. If the final
    // audit clock refuses, do not invent an admission receipt for that error.
    let result = match result {
        Err(coglet_hub::Error::Denied) => json!({"admission":"permission_denied"}),
        Ok(bytes) => {
            let reply = coglet_proto::wire::decode(&bytes).unwrap();
            super::policy_controls::rejected_record(
                &db,
                caller,
                request,
                &reply,
                original,
                "permission_denied",
            );
            reply
        }
        other => panic!("unexpected revoked promote: {other:?}"),
    };
    let after = super::admission_atomic::custody(&db);
    for ((table, old), (other, new)) in before.iter().zip(&after) {
        assert_eq!(table, other);
        if !matches!(
            table.as_str(),
            "audit"
                | "promotion_receipts"
                | "promotion_signing_watermarks"
                | "promotion_signing_reservations"
                | "promotion_installed_bases_v1"
        ) {
            assert_eq!(old, new, "revoked promote changed {table}");
        }
    }
    assert_eq!(before.len(), after.len());
    let (count, burned, reserved, installed): (i64, String, String, String) = db.query_row(
        "SELECT count(*),w.generation,r.generation,b.generation FROM promotion_signing_watermarks w JOIN promotion_signing_reservations r ON r.target=w.target JOIN promotion_installed_bases_v1 b ON b.operation_id=r.operation_id WHERE r.request_id=?1",
        [request["correlation_id"].as_str().unwrap()], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    let next = original["generation"]
        .as_u64()
        .unwrap()
        .checked_add(1)
        .unwrap()
        .to_string();
    assert_eq!(
        (count, burned, reserved, installed),
        (1, next.clone(), next.clone(), next)
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_unsigned_intents_v1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    unchanged(
        handler,
        reader,
        request["coglet"].as_str().unwrap(),
        original,
    )
    .await;
    retain(
        root,
        label,
        json!({"phase":"before_promote","request":request,"result":result,"receiver":original,"epoch":2,"signing_calls":0,"burned_reservations":1}),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn revoke_before_dispatch(
    kernel: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    target: &str,
    operation: &str,
    session: &coglet_proto::transport::Session,
    authority: Arc<OperatorAuthority>,
    signer: Arc<super::InstalledSigner>,
    epoch: Arc<AuthorityEpoch>,
    label: &str,
) {
    kernel.revoke_optimizer_authority(epoch).await.unwrap();
    assert!(authority.now_ms().is_err());
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before = super::admission_atomic::custody(&db);
    let result = kernel
        .dispatch_promotion(target, operation, session.clone(), authority, signer)
        .await;
    assert!(
        matches!(result, Err(coglet_hub::Error::Denied)),
        "exact revoked-authority refusal required: {result:?}"
    );
    assert_eq!(
        super::admission_atomic::custody(&db),
        before,
        "refused dispatch cannot mutate retained intent, evidence, artifacts or custody"
    );
    unchanged(handler, reader, target, original).await;
    retain(
        root,
        label,
        json!({"phase":"before_dispatch","operation":operation,"result":format!("{result:?}"),"receiver":original,"epoch":2,"signing_calls":0}),
    );
}
