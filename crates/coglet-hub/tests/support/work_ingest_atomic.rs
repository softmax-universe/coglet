//! Receiver custody through real encrypted peering with synthetic Work payloads.
//! Not compiled-consumer, private-provider, application drain or hosted proof.
use super::*;
use coglet_hub::{peering::PrivateClassification, work_router::CAP_REQUEST};
use rusqlite::Connection;

async fn inbound(env: &Env, tag: &str) -> Value {
    let req = env.request(tag, 1_000_000);
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    assert_eq!(
        env.a_dispatch(req["request"].as_str().unwrap(), MsgKind::Request)
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    req
}

// Reproduce only the historical committed-dequeue crash cut. Normal production
// ingestion no longer creates such rows. SQL here is fixture-only and carries
// no invented authentication, provider permission or private byte handoff.
fn legacy_stage(db: &Connection) -> (i64, String) {
    let (id, body): (i64, String) = db
        .query_row(
            "SELECT id,json_object('sender',sender,'origin',origin,'target',target,
         'actor',actor,'ticket',CASE WHEN ticket='' THEN NULL ELSE ticket END,
         'capability',capability,'household',household,'receiver',receiver,
         'payload',json(payload_json)) FROM peering_inbox ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    db.execute(
        "INSERT INTO work_router_staged(inbox_id,item) VALUES(?1,?2)",
        rusqlite::params![id, body],
    )
    .unwrap();
    (id, body)
}

fn original_route(env: &Env, req: &Value) -> Value {
    let db = Connection::open(&env.a.path).unwrap();
    let body: String = db
        .query_row(
            "SELECT request_json FROM peering_outbound WHERE correlation_id=?1",
            [req["request"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&body).unwrap()
}

fn inbox(db: &Connection) -> Vec<(i64, String)> {
    db.prepare("SELECT id,payload_json FROM peering_inbox ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[tokio::test]
async fn ingest_atomic_audit_failure_preserves_original_inbox_and_same_id_retry() {
    let env = Env::new().await;
    let req = inbound(&env, "b1").await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    let before_inbox = inbox(&db);
    let before_audit = env.b().audit().unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_receiver_audit BEFORE INSERT ON audit
        WHEN json_extract(NEW.record,'$.method')='work_router.admit'
        BEGIN SELECT RAISE(ABORT,'receiver audit failure'); END;",
    )
    .unwrap();
    assert!(matches!(
        env.b().work_router_ingest_inbox(true),
        Err(Error::Storage(_))
    ));
    assert_eq!(
        inbox(&db),
        before_inbox,
        "dequeue cannot commit before Work custody/audit"
    );
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None
    );
    assert_eq!(env.b().audit().unwrap(), before_audit);
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_router_staged", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute_batch("DROP TRIGGER fail_receiver_audit")
        .unwrap();
    *env.b.store.lock().unwrap() = Store::open(&env.b.path).unwrap();
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    assert!(inbox(&db).is_empty());
    assert_eq!(
        env.b()
            .work_router_assign_for(&env.b.witness, id, true, &NOW)
            .unwrap(),
        req
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM work_router_items WHERE request=?1",
            [id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    env.close().await;
}

#[tokio::test]
async fn ingest_atomic_suppressed_dequeue_cannot_publish_work_custody() {
    let env = Env::new().await;
    let req = inbound(&env, "b2").await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    let before = inbox(&db);
    let audit = env.b().audit().unwrap();
    db.execute_batch(
        "CREATE TRIGGER suppress_receiver_dequeue BEFORE DELETE ON peering_inbox
        BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    assert!(matches!(
        env.b().work_router_ingest_inbox(true),
        Err(Error::Unavailable)
    ));
    assert_eq!(inbox(&db), before);
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None
    );
    assert_eq!(env.b().audit().unwrap(), audit);
    db.execute_batch("DROP TRIGGER suppress_receiver_dequeue")
        .unwrap();
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    env.close().await;
}

#[tokio::test]
async fn ingest_atomic_legacy_recovery_requires_fresh_authority_and_exact_route() {
    let env = Env::new().await;
    let req = inbound(&env, "b3").await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    let (iid, body) = legacy_stage(&db);
    assert!(env.b().peering_dequeue_authorized(true).unwrap().is_some());
    *env.b.store.lock().unwrap() = Store::open(&env.b.path).unwrap();
    let audit = env.b().audit().unwrap();
    env.b().work_router_recover().unwrap();
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None,
        "ordinary recovery cannot borrow historical dequeue authority"
    );
    assert!(matches!(
        env.b()
            .work_router_recover_authorized(false, &original_route(&env, &req)),
        Err(Error::Denied)
    ));
    // Independent real Store setter commits AFTER historical authorized dequeue.
    let mut independent = Store::open(&env.b.path).unwrap();
    independent
        .peering_set_layer_grant(AuthorityLayer::ALL[0], CAP_REQUEST, false)
        .unwrap();
    assert!(matches!(
        env.b()
            .work_router_recover_authorized(true, &original_route(&env, &req)),
        Err(Error::Denied)
    ));
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None
    );
    assert_eq!(env.b().audit().unwrap(), audit);
    assert_eq!(
        db.query_row(
            "SELECT item FROM work_router_staged WHERE inbox_id=?1",
            [iid],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        body
    );
    independent
        .peering_set_layer_grant(AuthorityLayer::ALL[0], CAP_REQUEST, true)
        .unwrap();
    env.b()
        .work_router_recover_authorized(true, &original_route(&env, &req))
        .unwrap();
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(
        env.b()
            .work_router_assign_for(&env.b.witness, id, true, &NOW)
            .unwrap(),
        req
    );
    env.b()
        .work_router_recover_authorized(true, &original_route(&env, &req))
        .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM work_router_items WHERE request=?1",
            [id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    env.close().await;
}

#[tokio::test]
async fn ingest_atomic_legacy_recovery_authenticates_complete_original_envelope() {
    let env = Env::new().await;
    let req = inbound(&env, "b5").await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    let (iid, body) = legacy_stage(&db);
    assert!(env.b().peering_dequeue_authorized(true).unwrap().is_some());
    let original = original_route(&env, &req);
    let audit = env.b().audit().unwrap();
    // Keep staged payload/route identical, change only omitted envelope fields.
    // A current public route must not bless a forged historical disclosure pin.
    for field in ["deadline", "correlation_id"] {
        let mut altered = original.clone();
        altered[field] = if field == "deadline" {
            json!(2_000_000)
        } else {
            json!("b6".repeat(16))
        };
        assert!(matches!(
            env.b().work_router_recover_authorized(true, &altered),
            Err(Error::Denied)
        ));
        assert_eq!(
            env.b().work_router_state(WorkRole::Executor, id).unwrap(),
            None
        );
        assert_eq!(env.b().audit().unwrap(), audit);
        assert_eq!(
            db.query_row(
                "SELECT item FROM work_router_staged WHERE inbox_id=?1",
                [iid],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            body
        );
    }
    let mut private = original.clone();
    private["private"] =
        json!({"source":format!("surface:{}","ab".repeat(32)),"owner":env.exec,"epoch":1});
    assert!(matches!(
        env.b().work_router_recover_authorized(true, &private),
        Err(Error::Denied)
    ));
    // Exact authenticated envelope succeeds after all unchanged negative cases.
    env.b()
        .work_router_recover_authorized(true, &original)
        .unwrap();
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    env.close().await;
}

#[tokio::test]
async fn ingest_atomic_legacy_missing_private_provenance_remains_inert() {
    let env = Env::new().await;
    let req = inbound(&env, "b4").await;
    let id = req["request"].as_str().unwrap();
    let db = Connection::open(&env.b.path).unwrap();
    legacy_stage(&db);
    assert!(env.b().peering_dequeue_authorized(true).unwrap().is_some());
    let route = PeerRoutePin {
        household: env.link_a.household.clone(),
        sender: env.hub_a.clone(),
        receiver: env.hub_b.clone(),
        origin: env.face.clone(),
        target: env.exec.clone(),
        capability: CAP_REQUEST.into(),
    };
    let mut independent = Store::open(&env.b.path).unwrap();
    independent
        .peering_set_private_classification(
            &route,
            &PrivateClassification::Private {
                source: format!("surface:{}", "ab".repeat(32)),
                owner: env.exec.clone(),
                epoch: 1,
                active: true,
            },
        )
        .unwrap();
    let before = env.b().audit().unwrap();
    assert!(matches!(
        env.b()
            .work_router_recover_authorized(true, &original_route(&env, &req)),
        Err(Error::Denied)
    ));
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, id).unwrap(),
        None
    );
    assert_eq!(env.b().audit().unwrap(), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_router_staged", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    // Explicit public restoration is a test-only synthetic classification;
    // no private contents or original installation are relabelled here.
    independent
        .peering_set_private_classification(&route, &PrivateClassification::Public)
        .unwrap();
    env.b()
        .work_router_recover_authorized(true, &original_route(&env, &req))
        .unwrap();
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    env.close().await;
}
