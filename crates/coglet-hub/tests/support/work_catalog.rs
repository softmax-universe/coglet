//! Generic catalog proof over actual authenticated peering and durable Stores.
use super::*;
use coglet_hub::work_router::WorkCatalogBinding;
use sha2::{Digest, Sha256};
const RAW: &[u8] = include_bytes!("../../../../spec/extensions/example.intent.catalog.json");
fn binding() -> WorkCatalogBinding {
    WorkCatalogBinding {
        pin: hex::encode(Sha256::digest(RAW)),
        kinds: vec!["example.move".into()],
        body: "example-body-1".into(),
        target: "example-target-1".into(),
    }
}
fn executor_link(e: &Env) -> WorkLink {
    WorkLink {
        role: WorkRole::Executor,
        local_router: e.link_a.remote_router.clone(),
        remote_router: e.link_a.local_router.clone(),
        send_actor: e.link_a.recv_actor.clone(),
        recv_actor: e.link_a.send_actor.clone(),
        witness: WitnessPin::of(&e.b.witness),
        ..e.link_a.clone()
    }
}
fn register(e: &Env) {
    for (n, l) in [(&e.a, e.link_a.clone()), (&e.b, executor_link(e))] {
        n.store
            .lock()
            .unwrap()
            .work_catalog_register(
                &l,
                n.registrar.as_ref().unwrap(),
                &n.witness,
                RAW,
                &binding(),
                &NOW,
            )
            .unwrap();
    }
}
fn request(e: &Env, id: &str) -> Value {
    let mut r = e.request(id, 1_000_000);
    r.as_object_mut().unwrap().remove("text");
    r["catalog"] = json!(binding().pin);
    r["kind"] = json!("example.move");
    r["body"] = json!(binding().body);
    r["target"] = json!(binding().target);
    r["payload"] = json!({"steps":2});
    r
}
async fn assign(e: &Env, r: &Value) {
    let id = r["request"].as_str().unwrap();
    e.a()
        .work_router_admit_request(&e.a.witness, r, &NOW)
        .unwrap();
    assert_eq!(
        e.a_dispatch(id, MsgKind::Request).await.unwrap().as_deref(),
        Some("accepted")
    );
    assert_eq!(
        e.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.into())
    );
    assert!(
        e.b().work_router_assign(id, true, &NOW).is_err(),
        "unattributed legacy assignment must fail"
    );
    assert_eq!(
        e.b()
            .work_router_assign_for(&e.b.witness, id, true, &NOW)
            .unwrap(),
        *r
    );
}
#[tokio::test]
async fn intent_catalog_contract_tests_oversized_dag_rejected_before_runtime_loader() {
    let e = Env::with_catalog(false, true).await;
    let mut cat: Value = serde_json::from_slice(RAW).unwrap();
    cat["rules"]["dag0"] = json!({"op":"primitive","name":"text"});
    for level in 1..=24 {
        let reference = json!({"op":"ref","name":format!("dag{}", level - 1)});
        cat["rules"][format!("dag{level}")] =
            json!({"op":"union","items":[reference.clone(), reference]});
    }
    let raw = serde_json::to_vec(&cat).unwrap();
    assert!(raw.len() < 65536);
    let mut b = binding();
    b.pin = hex::encode(Sha256::digest(&raw));
    let started = std::time::Instant::now();
    assert!(
        e.a()
            .work_catalog_register(
                &e.link_a,
                e.a.registrar.as_ref().unwrap(),
                &e.a.witness,
                &raw,
                &b,
                &NOW,
            )
            .is_err()
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    // Rejection must leave the link available for a valid registration.
    register(&e);
    e.close().await;
}
#[tokio::test]
async fn intent_catalog_contract_tests_registration_is_digest_pinned_and_grant_gated() {
    let e = Env::with_catalog(false, true).await;
    let b = binding();
    coglet_runtime::TrustedExtensionCatalog::from_pinned_bytes(RAW, &b.pin)
        .expect("same catalog must install in the real runtime loader");
    assert_eq!(
        b.pin,
        include_str!("../../../../spec/extensions/example.intent.catalog.sha256").trim()
    );
    let mut bad = b.clone();
    bad.pin = "0".repeat(64);
    assert!(
        e.a()
            .work_catalog_register(
                &e.link_a,
                e.a.registrar.as_ref().unwrap(),
                &e.a.witness,
                RAW,
                &bad,
                &NOW
            )
            .is_err()
    );
    assert!(
        e.a()
            .work_catalog_register(&e.link_a, &e.a.witness, &e.a.witness, RAW, &b, &NOW)
            .is_err()
    );
    assert!(
        e.a()
            .work_catalog_register(
                &e.link_a,
                e.a.registrar.as_ref().unwrap(),
                &e.b.witness,
                RAW,
                &b,
                &NOW
            )
            .is_err()
    );
    // Rehashing malicious schema bytes is insufficient: common custody rules are frozen.
    let mut cat: Value = serde_json::from_slice(RAW).unwrap();
    cat["rules"]["intent-cancel"] = json!({"op":"primitive","name":"any"});
    let raw = serde_json::to_vec(&cat).unwrap();
    bad.pin = hex::encode(Sha256::digest(&raw));
    assert!(
        e.a()
            .work_catalog_register(
                &e.link_a,
                e.a.registrar.as_ref().unwrap(),
                &e.a.witness,
                &raw,
                &bad,
                &NOW
            )
            .is_err()
    );
    register(&e);
    register(&e); // exact idempotent retry
    assert_eq!(
        e.a()
            .work_catalog_for(WorkRole::Origin, &e.face)
            .unwrap()
            .unwrap(),
        RAW
    );
    let mut changed = b.clone();
    changed.body = "other-body".into();
    assert!(
        e.a()
            .work_catalog_register(
                &e.link_a,
                e.a.registrar.as_ref().unwrap(),
                &e.a.witness,
                RAW,
                &changed,
                &NOW
            )
            .is_err()
    );
    let db = rusqlite::Connection::open(&e.a.path).unwrap();
    assert!(
        db.execute("UPDATE work_catalog_bindings SET binding='{}'", [])
            .is_err()
    );
    assert!(db.execute("DELETE FROM work_catalog_bindings", []).is_err());
    assert!(
        db.execute(
            "INSERT OR REPLACE INTO work_catalog_bindings SELECT * FROM work_catalog_bindings",
            []
        )
        .is_err()
    );
    e.close().await;
}
#[tokio::test]
async fn intent_catalog_contract_tests_reject_configuration_witness_as_consumer() {
    let e = Env::with_catalog(false, true).await;
    let registrar = e.a.registrar.as_ref().unwrap();
    let mut link = e.link_a.clone();
    link.witness = WitnessPin::of(registrar);
    link.remote_router = format!("hub:{}", SecretKey::generate().public());
    e.a().work_router_pin_link(&link).unwrap();
    assert!(
        e.a()
            .work_catalog_register(&link, registrar, registrar, RAW, &binding(), &NOW)
            .is_err()
    );
    e.close().await;
}
#[tokio::test]
async fn intent_catalog_contract_tests_full_artifact_and_schema_mapping_validation() {
    let e = Env::with_catalog(false, true).await;
    for mutation in 0..4 {
        let mut cat: Value = serde_json::from_slice(RAW).unwrap();
        match mutation {
            0 => cat["version"] = json!(999),
            1 => {
                let schemas = cat["schemas"].as_object_mut().unwrap();
                let report = schemas
                    .keys()
                    .find(|k| k.contains("report"))
                    .unwrap()
                    .clone();
                schemas.insert(report, json!("intent-empty"));
            }
            2 => cat["unexpected"] = json!(true),
            _ => cat["rules"]["unused-invalid"] = json!({"op":"not-an-ir-op"}),
        }
        let raw = serde_json::to_vec(&cat).unwrap();
        let mut b = binding();
        b.pin = hex::encode(Sha256::digest(&raw));
        assert!(
            e.a()
                .work_catalog_register(
                    &e.link_a,
                    e.a.registrar.as_ref().unwrap(),
                    &e.a.witness,
                    &raw,
                    &b,
                    &NOW
                )
                .is_err(),
            "mutation {mutation}"
        );
    }
    // Failed validation must not permanently occupy the immutable link.
    register(&e);
    e.close().await;
}
#[tokio::test]
async fn intent_catalog_contract_tests_revoked_sibling_does_not_poison_legacy_link() {
    let e = Env::with_catalog(false, true).await;
    register(&e);
    e.a().work_router_revoke_link(&e.link_a).unwrap();
    let mut legacy = e.link_a.clone();
    legacy.remote_router = format!("hub:{}", SecretKey::generate().public());
    e.a().work_router_pin_link(&legacy).unwrap();
    let r = e.request("c6", 1_000_000);
    e.a()
        .work_router_admit_request(&e.a.witness, &r, &NOW)
        .unwrap();
    e.close().await;
}
#[tokio::test]
async fn intent_work_admission_tests_unknown_kind_body_target_and_schema_fail_closed() {
    let e = Env::with_catalog(false, true).await;
    let r = request(&e, "c1");
    assert!(
        e.a()
            .work_router_admit_request(&e.a.witness, &r, &NOW)
            .is_err(),
        "unregistered kind"
    );
    register(&e);
    for (key, value) in [
        ("kind", json!("example.unknown")),
        ("catalog", json!("0".repeat(64))),
        ("body", json!("other-body")),
        ("target", json!("other-target")),
        ("payload", json!({"steps":11})),
        ("payload", json!({"steps":2,"extra":true})),
        ("epoch", json!(0)),
    ] {
        let mut bad = r.clone();
        bad[key] = value;
        assert!(
            e.a()
                .work_router_admit_request(&e.a.witness, &bad, &NOW)
                .is_err(),
            "{key}"
        );
    }
    e.a()
        .work_router_admit_request(&e.a.witness, &r, &NOW)
        .unwrap();
    let mut conflict = r.clone();
    conflict["payload"]["steps"] = json!(3);
    assert!(matches!(
        e.a()
            .work_router_admit_request(&e.a.witness, &conflict, &NOW),
        Err(Error::Conflict(_))
    ));
    e.close().await;
}
#[tokio::test]
async fn receipt_tests_generic_real_peering_single_terminal_and_reopen() {
    let e = Env::with_catalog(false, true).await;
    register(&e);
    let r = request(&e, "c2");
    let id = r["request"].as_str().unwrap();
    assign(&e, &r).await;
    let done = e.complete(&r, "succeeded");
    assert!(
        e.b()
            .work_router_complete(&e.a.witness, &done, &NOW)
            .is_err()
    );
    assert_eq!(
        e.b()
            .work_router_complete(&e.b.witness, &done, &NOW)
            .unwrap(),
        "terminal"
    );
    let mut reopened = Store::open(&e.b.path).unwrap();
    assert_eq!(
        reopened
            .work_router_complete(&e.b.witness, &done, &NOW)
            .unwrap(),
        "terminal"
    );
    assert!(
        reopened
            .work_router_complete(&e.b.witness, &e.complete(&r, "failed"), &NOW)
            .is_err()
    );
    assert_eq!(
        e.b_dispatch(id, MsgKind::Report).await.unwrap().as_deref(),
        Some("accepted")
    );
    assert!(matches!(
        e.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report { terminal: true, .. }
    ));
    assert_eq!(
        e.a()
            .work_router_take_report(&e.a.witness, id, true, &NOW)
            .unwrap(),
        done
    );
    let mut origin = Store::open(&e.a.path).unwrap();
    assert_eq!(
        origin
            .work_catalog_for(WorkRole::Origin, &e.face)
            .unwrap()
            .unwrap(),
        RAW
    );
    origin.work_router_ack_report(id).unwrap();
    assert_eq!(
        origin
            .work_router_state(WorkRole::Origin, id)
            .unwrap()
            .as_deref(),
        Some("reported")
    );
    e.close().await;
}
#[tokio::test]
async fn receipt_tests_generic_lost_assignment_is_unknown_nonretryable_after_reopen() {
    let e = Env::with_catalog(false, true).await;
    register(&e);
    let r = request(&e, "c5");
    let id = r["request"].as_str().unwrap();
    assign(&e, &r).await;
    let mut reopened = Store::open(&e.b.path).unwrap();
    assert!(
        reopened
            .work_router_assign_for(&e.b.witness, id, true, &NOW)
            .is_err()
    );
    assert_eq!(
        reopened.work_router_expire(Some(1_000_000)).unwrap(),
        vec![id]
    );
    assert!(
        reopened
            .work_router_complete(&e.b.witness, &e.complete(&r, "succeeded"), &NOW)
            .is_err()
    );
    let db = rusqlite::Connection::open(&e.b.path).unwrap();
    let terminal: String = db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='executor' AND request=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let terminal: Value = serde_json::from_str(&terminal).unwrap();
    assert_eq!(terminal["error"]["retryable"], false);
    assert_eq!(terminal["error"]["details"]["effect"], "unknown");
    e.close().await;
}
#[tokio::test]
async fn intent_work_admission_tests_registrar_revoke_fences_assignment() {
    let e = Env::with_catalog(false, true).await;
    register(&e);
    let r = request(&e, "c3");
    let id = r["request"].as_str().unwrap();
    e.a()
        .work_router_admit_request(&e.a.witness, &r, &NOW)
        .unwrap();
    e.a_dispatch(id, MsgKind::Request).await.unwrap();
    e.b().work_router_ingest_inbox(true).unwrap();
    let reg = e.b.registrar.as_ref().unwrap();
    let mut db = rusqlite::Connection::open(&e.b.path).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    Authority::revoke_grant_in(&tx, reg.hub, &reg.grant.method, Some(&reg.target), 6).unwrap();
    tx.commit().unwrap();
    assert!(
        e.b()
            .work_router_assign_for(&e.b.witness, id, true, &NOW)
            .is_err()
    );
    e.close().await;
}
#[tokio::test]
async fn receipt_tests_generic_cancel_and_crash_after_assignment_never_redispatch() {
    let e = Env::with_catalog(false, true).await;
    register(&e);
    let r = request(&e, "c4");
    let id = r["request"].as_str().unwrap();
    assign(&e, &r).await;
    let mut cancel = r.clone();
    for k in ["kind", "body", "target", "payload", "catalog"] {
        cancel.as_object_mut().unwrap().remove(k);
    }
    e.a()
        .work_router_cancel(&e.a.witness, &cancel, &NOW)
        .unwrap();
    e.a_dispatch(id, MsgKind::Cancel).await.unwrap();
    assert_eq!(
        e.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Cancel(id.into())
    );
    assert!(
        e.b()
            .work_router_complete(&e.b.witness, &e.complete(&r, "succeeded"), &NOW)
            .is_err()
    );
    let mut reopened = Store::open(&e.b.path).unwrap();
    assert!(
        reopened
            .work_router_assign_for(&e.b.witness, id, true, &NOW)
            .is_err()
    );
    // Existing recovery marks attempted-but-unfinished effect unknown/nonretryable.
    let state = reopened
        .work_router_state(WorkRole::Executor, id)
        .unwrap()
        .unwrap();
    assert_ne!(state, "claimed");
    e.close().await;
}
