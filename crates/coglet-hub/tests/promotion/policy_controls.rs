//! Every negative uses one original native evaluation; no reissue after refusal.
#![allow(clippy::too_many_arguments)]
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use serde_json::Value;
pub(super) fn retain(mode: u8, value: &Value) {
    let dir = evidence_directory("policy");
    std::fs::write(
        dir.join(format!("mode-{mode}.json")),
        serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
}
pub(super) async fn refuse_proposal(
    k: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
    authority: &Arc<OperatorAuthority>,
    caller: &PromotionCaller,
    proposal: &Value,
    mode: u8,
) {
    let result = k
        .promotion_request(
            caller.clone(),
            wire::encode(proposal).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap();
    let reply = wire::decode(&result).unwrap();
    assert_eq!(reply["ok"], false, "mode {mode}: {reply}");
    approval_controls::unchanged(root, handler, reader, basis).await;
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM promotion_signing_reservations",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let audit: String = db.query_row("SELECT record FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')='propose'", [proposal["correlation_id"].as_str().unwrap()], |r| r.get(0)).unwrap();
    let audit: Value = serde_json::from_str(&audit).unwrap();
    assert_eq!(audit["phase"], "rejected");
    assert_eq!(audit["before_commit"], audit["after_commit"]);
    retain(
        mode,
        &json!({"proposal":proposal,"reply":reply,"audit":audit,"original_native_report":authority.report()}),
    );
}
pub(super) async fn before_propose(
    k: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
    authority: &Arc<OperatorAuthority>,
    caller: &PromotionCaller,
    original: &Value,
    source: &OriginalClockSource,
    mode: u8,
) {
    let mut proposal = original.clone();
    match mode {
        12 => proposal["policy_revision"] = json!("d2".repeat(16)),
        13 => proposal["gates"][0]["evidence_ref"] = json!("forged:native-report"),
        // Explicit tampered future-dated report; not a natural future observation.
        14 => proposal["gates"][0]["checked_at_ms"] = json!(source.now_ms().unwrap() + 1_000),
        15 => {
            let checked = original["gates"][0]["checked_at_ms"].as_u64().unwrap();
            while source.now_ms().unwrap() - checked < 10_000 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            // Same unchanged report and original source, still live before request.
            assert_eq!(proposal, *original);
            assert!(source.now_ms().unwrap() - checked < 30_000);
        }
        _ => unreachable!(),
    }
    refuse_proposal(
        k, root, handler, reader, basis, authority, caller, &proposal, mode,
    )
    .await;
}
pub(super) async fn overflow(
    k: &Kernel,
    root: &Path,
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
    operator: &Operator,
    peer: &tokio::net::UnixStream,
    authority: &Arc<OperatorAuthority>,
    caller: &PromotionCaller,
    promote: &Value,
) {
    let installed = operator.installed_basis(peer, handler).await.unwrap();
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    db.execute("INSERT INTO promotion_signing_watermarks VALUES(?1,?2) ON CONFLICT(target) DO UPDATE SET generation=excluded.generation", rusqlite::params![basis.target(), u64::MAX.to_string()]).unwrap();
    let result = k
        .promotion_request_installed(
            caller.clone(),
            wire::encode(promote).unwrap(),
            installed,
            authority.clone(),
        )
        .await
        .unwrap();
    let reply = wire::decode(&result).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    for table in [
        "promotion_signing_reservations",
        "promotion_unsigned_intents_v1",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    approval_controls::unchanged(root, handler, reader, basis).await;
    retain(
        16,
        &json!({"allocator_watermark":u64::MAX.to_string(),"reply":reply,"original_native_report":authority.report()}),
    );
}
