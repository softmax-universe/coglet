//! Actual encrypted current receipt receiver against trusted seeded historical
//! SQL custody. This is NOT old-wire admission or a historical daemon mutation.
use super::*;
use coglet_proto::retired_method::RetiredMethod;
use rusqlite::{Connection, params};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn historical_receipt_preserves_original_authority_and_bytes_over_current_iroh() {
    let mut env = Env::new(0xD5, Options::receipts()).await.unwrap();
    let id = correlation(0xD5B);
    let unknown = correlation(0xD5C);
    let receipt = json!({"operation_id":id,"state":"applied","step":0,"error":null});
    let db = Connection::open(env.root.join("authority.sqlite")).unwrap();
    let method = RetiredMethod::CodePush.as_str();
    let peer = env.hub_key.public().to_string();
    let expires = DELEGATION_EXPIRES.to_string();
    // Current APIs reject this method. These exact original historical rows are
    // seeded through trusted SQL solely to exercise the production read path.
    db.execute(
        "INSERT INTO proto_grants(peer,method,target,expires,generation) VALUES(?1,?2,?3,?4,?5)",
        params![peer, method, env.coglet, expires, GRANT_GEN.to_string()],
    )
    .unwrap();
    db.execute("INSERT INTO proto_scopes(peer,actor,ticket,method,target,expires,generation) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![peer,env.actor,env.ticket,method,env.coglet,expires,GRANT_GEN.to_string()]).unwrap();
    db.execute("INSERT INTO proto_ref_audit(id,hub,coglet,ref,mode,signed,peer,actor,ticket,grant_generation,delegation_generation,accepted_at,bundle) VALUES(9001,?1,?2,'refs/heads/hub','authoritative','{}',?1,?3,?4,?5,NULL,?6,X'010203')",params![peer,env.coglet,env.actor,env.ticket,GRANT_GEN.to_string(),T0.to_string()]).unwrap();
    db.execute("INSERT INTO proto_git_operations(peer,operation_id,target,digest,receipt,audit_id) VALUES(?1,?2,?3,'original-digest',?4,9001)",params![peer,id,env.coglet,receipt.to_string()]).unwrap();
    db.execute("INSERT INTO proto_git_intents(peer,operation_id,target,request) VALUES(?1,?2,?3,'{\"retained\":true}')",params![peer,id,env.coglet]).unwrap();
    let snapshot = || -> (String, String, String, String, Vec<u8>) {
        db.query_row("SELECT o.digest,o.receipt,i.request,a.signed,a.bundle FROM proto_git_operations o JOIN proto_git_intents i USING(peer,operation_id,target) JOIN proto_ref_audit a ON a.id=o.audit_id WHERE o.operation_id=?1", [&id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
    };
    let original = snapshot();
    assert_eq!(result_of(&receipt_of(&mut env, &id).await), receipt);
    let actor = env.actor.clone();
    for ticket in [Some(OTHER_TICKET), None] {
        let known = receipt_as(&mut env, &id, &actor, ticket).await;
        let never = receipt_as(&mut env, &unknown, &actor, ticket).await;
        assert_eq!(error_code(&known), "not_found", "{known}");
        assert_eq!(error_of(&known), error_of(&never));
    }
    let other = env.other_actor.clone();
    assert_eq!(
        error_code(&receipt_as(&mut env, &id, &other, Some(TICKET)).await),
        "not_found"
    );
    env.restart_handler().await;
    assert_eq!(result_of(&receipt_of(&mut env, &id).await), receipt);
    // Current patch authority remains fully provisioned, but cannot disclose an
    // original receipt once its *original-method* grant is revoked.
    assert_eq!(
        db.execute("DELETE FROM proto_grants WHERE method=?1", [method])
            .unwrap(),
        1
    );
    let known = receipt_of(&mut env, &id).await;
    let never = receipt_of(&mut env, &unknown).await;
    assert_eq!(error_code(&known), "not_found", "{known}");
    assert_eq!(error_of(&known), error_of(&never));
    let current: i64 = db
        .query_row(
            "SELECT count(*) FROM proto_grants WHERE method='manage.patch'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(current, 1);
    assert_eq!(snapshot(), original);
}
