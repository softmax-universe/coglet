use super::*;

// Retained storage-boundary fixture only: no removed code-push wire operation
// or current provisioning is exercised or enabled by these seeded rows.
fn seed_retained_push_receipt(f: &Fixture) -> Value {
    let db = rusqlite::Connection::open(authority_path(f)).unwrap();
    let method = coglet_proto::retired_method::RetiredMethod::CodePush.as_str();
    let id = "ee".repeat(16);
    let receipt = json!({"operation_id":id,"state":"applied","step":0,"error":null});
    db.execute("INSERT INTO proto_grants(peer,method,target,expires,generation) VALUES(?1,?2,?3,'1000','7')",
        rusqlite::params![f.hub.id().to_string(),method,f.coglet]).unwrap();
    db.execute("INSERT INTO proto_scopes(peer,actor,ticket,method,target,expires,generation) VALUES(?1,?2,'',?3,?4,'1000','7')",
        rusqlite::params![f.hub.id().to_string(),f.owner,method,f.coglet]).unwrap();
    db.execute("INSERT INTO proto_ref_audit(id,hub,coglet,ref,mode,signed,peer,actor,ticket,grant_generation,delegation_generation,accepted_at,bundle) VALUES(1,'hub',?1,'refs/heads/hub','authoritative','{}',?2,?3,NULL,'7',NULL,'10',X'')",
        rusqlite::params![f.coglet,f.hub.id().to_string(),f.owner]).unwrap();
    db.execute("INSERT INTO proto_git_operations(peer,operation_id,target,digest,receipt,audit_id) VALUES(?1,?2,?3,'retained-fixture',?4,1)",
        rusqlite::params![f.hub.id().to_string(),id,f.coglet,serde_json::to_string(&receipt).unwrap()]).unwrap();
    receipt
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retained_public_push_receipt_has_explicit_publication_custody() {
    let f = fixture_history(false, false, false, false).await;
    let saved = seed_retained_push_receipt(&f);
    let mut request = metadata_request(&f, "hub.receipt", 530);
    request["params"]["operation_id"] = saved["operation_id"].clone();
    let positive = f.hub_session.request(request.clone()).await.unwrap();
    assert_eq!(positive["result"], saved, "{positive}");
    f.wait_idle().await;
    f.gate.hold.store(true, Ordering::SeqCst);
    let mut recv = raw_request(&f, &request).await;
    f.wait_entered(1).await;
    let mut db = rusqlite::Connection::open(authority_path(&f)).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    // Retired authority cannot be newly provisioned through current methods.
    // Model its durable revocation without inventing a removed wire operation.
    tx.execute("UPDATE proto_grants SET expires='0',generation='8' WHERE peer=?1 AND method=?2 AND target=?3",
        rusqlite::params![f.hub.id().to_string(),coglet_proto::retired_method::RetiredMethod::CodePush.as_str(),f.coglet]).unwrap();
    tx.commit().unwrap();
    f.gate.release();
    reset_without_bytes(&mut recv).await;
    f.wait_idle().await;
    f.finish().await;

    // A real private target cannot use that retained public-method ledger as
    // continuing export authority or reveal whether this ID exists.
    let f = bound_fixture().await;
    let saved = seed_retained_push_receipt(&f);
    let mut request = metadata_request(&f, "hub.receipt", 531);
    request["params"]["operation_id"] = saved["operation_id"].clone();
    let denied = f.hub_session.request(request.clone()).await.unwrap();
    request["params"]["operation_id"] = json!("ff".repeat(16));
    let missing = f.hub_session.request(request).await.unwrap();
    assert_eq!(denied["error"]["code"], "permission_denied");
    assert_eq!(denied["error"], missing["error"]);
    assert!(denied.get("result").is_none());
    f.finish().await;
}
