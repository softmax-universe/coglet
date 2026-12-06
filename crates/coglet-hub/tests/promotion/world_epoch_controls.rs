//! Actual compiled world reports cannot outlive the trusted supervisor's
//! Optimizer authority epoch. This is NOT an OS boot/session change proof.
use super::*;
use coglet_hub::{
    build::operator::{AuthorityEpoch, OperatorAuthority},
    kernel::promotion::{GateAuthority, PromotionAuthority},
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    fixture: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    original: &Value,
    caller: &PromotionCaller,
    proposal: &Value,
    scope: &coglet_hub::build::operator::BuildScope,
    authority: Arc<OperatorAuthority>,
    epoch: Arc<AuthorityEpoch>,
    label: &str,
) {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let binding = GateBinding {
        coglet: scope.coglet.clone(),
        repo: scope.repo.clone(),
        candidate: scope.candidate.clone(),
        base: scope.base.clone(),
        policy_revision: scope.policy_revision.clone(),
        wasm_sha256: scope.wasm_sha256.clone(),
    };
    assert_eq!(epoch.current().unwrap(), 1);
    authority
        .authorize(caller, &scope.coglet, "propose")
        .unwrap();
    for report in authority.reports() {
        authority.verify(report, &binding).unwrap();
    }
    let before_receiver = super::admission_atomic::custody(
        &rusqlite::Connection::open(fixture.join("device.db")).unwrap(),
    );
    // The ONLY authority change is the existing trusted-local Kernel operation:
    // boundary mutex + sole-Store transaction, no direct SQL epoch rewrite.
    assert_eq!(
        kernel
            .revoke_optimizer_authority(epoch.clone())
            .await
            .unwrap(),
        2
    );
    assert_eq!(epoch.current().unwrap(), 2);
    let mut reopened = Store::open(root.join("kernel.db")).unwrap();
    assert_eq!(
        AuthorityEpoch::open(&mut reopened, "optimizer")
            .unwrap()
            .current()
            .unwrap(),
        2
    );
    let before = super::admission_atomic::custody(&db);
    assert!(
        authority
            .authorize(caller, &scope.coglet, "propose")
            .is_err()
    );
    for report in authority.reports() {
        assert!(authority.verify(report, &binding).is_err());
    }
    let result = kernel
        .promotion_request(
            caller.clone(),
            coglet_proto::wire::encode(proposal).unwrap(),
            authority.clone(),
        )
        .await;
    // Preserve the original result and immutable report BEFORE verdict assertions.
    let after = super::admission_atomic::custody(&db);
    if let Some(path) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let dir = std::path::PathBuf::from(path).join(label);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("supervisor-authority-epoch.json"), serde_json::to_vec(&json!({
            "before_epoch":1,"after_epoch":epoch.current().unwrap(),"request":proposal,"result":format!("{result:?}"),
            "scope":scope,"reports":authority.reports().collect::<Vec<_>>(),
            "custody_before_refusal":before,"custody_after_refusal":after,
            "limitation":"original live OS evidence session; supervisor Optimizer authority epoch changed through Kernel; NOT OS boot/session rollover or reconstructed authority"
        })).unwrap()).unwrap();
    }
    // The revoked epoch also invalidates the authority's audit clock. Kernel
    // must not fabricate a rejection receipt or timestamp. The earlier trusted
    // revocation itself remains audited; this request makes NO Store mutation.
    assert!(
        matches!(result, Err(coglet_hub::Error::Denied)),
        "{result:?}"
    );
    assert_eq!(before, after);
    let revoked: i64 = db.query_row(
        "SELECT count(*) FROM audit WHERE json_extract(record,'$.method')='local.optimizer.authority.revoke' AND json_extract(record,'$.authority')='optimizer' AND json_extract(record,'$.generation')=2",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(revoked, 1);
    assert_eq!(
        super::admission_atomic::custody(
            &rusqlite::Connection::open(root.join("kernel.db")).unwrap()
        ),
        after
    );
    assert_eq!(
        super::admission_atomic::custody(
            &rusqlite::Connection::open(fixture.join("device.db")).unwrap()
        ),
        before_receiver
    );
    assert_eq!(
        handler
            .installed_patch_basis(&scope.coglet, reader)
            .await
            .unwrap()
            .applied(),
        original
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
}
