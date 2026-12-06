//! Genuine receiver-delegation revocation after compiled-world installed admission.
//! This is a pre-sign currentness control, not a held-preflight ticket race.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn prove(
    kernel: &Kernel,
    root: &Path,
    receiver_root: &Path,
    hub: iroh::EndpointId,
    target: &str,
    operation: &str,
    session: &coglet_proto::transport::Session,
    authority: Arc<coglet_hub::build::operator::OperatorAuthority>,
    signer: Arc<InstalledSigner>,
    boundary: &Arc<CrashBoundary>,
    label: &str,
) {
    // Revoke the ORIGINAL receiver delegation permanently; do not attach another
    // witness, recreate the Operator, refresh evidence or regrant for cleanup.
    Authority::open(receiver_root.join("device.db"))
        .unwrap()
        .revoke_delegation(hub, target)
        .unwrap();
    let receiver = rusqlite::Connection::open(receiver_root.join("device.db")).unwrap();
    let hub_db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let before_receiver = admission_atomic::custody(&receiver);
    let before_hub = admission_atomic::custody(&hub_db);
    let before_requests = boundary.requests.lock().unwrap().clone();
    let result = kernel
        .dispatch_promotion(
            target,
            operation,
            session.clone(),
            authority,
            signer.clone(),
        )
        .await;
    assert!(
        matches!(result, Err(coglet_hub::Error::Denied)),
        "{result:?}"
    );
    assert_eq!(signer.calls.load(Ordering::SeqCst), 0);
    assert_eq!(*boundary.requests.lock().unwrap(), before_requests);
    let after_receiver = admission_atomic::custody(&receiver);
    let after_hub = admission_atomic::custody(&hub_db);
    assert_eq!(
        after_receiver, before_receiver,
        "no receiver writer after revocation"
    );
    assert_eq!(before_hub.len(), after_hub.len());
    for ((table, old), (after_table, new)) in before_hub.iter().zip(&after_hub) {
        assert_eq!(table, after_table);
        if matches!(table.as_str(), "promotion_dispatch_signing_v1" | "audit") {
            // Claiming signing is an irreversible one-shot burn and is audited.
            // This is not a signature, transport attempt or receiver mutation.
            assert_eq!(new.len(), old.len() + 1, "{table}");
            assert!(
                old.iter().all(|row| new.contains(row)),
                "old {table} changed"
            );
        } else {
            assert_eq!(new, old, "revoked receiver changed {table}");
        }
    }
    assert_eq!(
        hub_db
            .query_row(
                "SELECT count(*) FROM build_artifacts WHERE id=?1",
                [operation],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    for table in ["promotion_outbox", "promotion_dispatch_attempts"] {
        assert_eq!(
            hub_db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0,
            "{table}"
        );
    }
    let signing: String = hub_db.query_row(
        "SELECT record FROM audit WHERE json_extract(record,'$.method')='promotion.dispatch.signing' AND json_extract(record,'$.operation_id')=?1",
        [operation], |r|r.get(0)).unwrap();
    let signing: Value = serde_json::from_str(&signing).unwrap();
    if let Some(evidence) = std::env::var_os("COGLET_M3_EVIDENCE_DIR") {
        let evidence = std::path::PathBuf::from(evidence).join(label);
        std::fs::create_dir_all(&evidence).unwrap();
        std::fs::write(evidence.join("receiver-revocation.json"), serde_json::to_vec(&json!({
            "operation":operation,"target":target,"dispatch":"permission_denied",
            "signer_calls":0,"transport_requests_unchanged":true,
            "receiver_custody_unchanged":true,"signing_claim_audit":signing,
            "limitation":"trusted-local in-process witness; committed receiver revocation before dispatch, not a held-preflight/ticket race or six-gate acceptance"})).unwrap()).unwrap();
    }
}
