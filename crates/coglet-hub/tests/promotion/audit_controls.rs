//! Native-evaluated, ticket-bound admission and independent policy writer controls.
//! Reopening receipts is not authority or probation recovery.
#![allow(clippy::too_many_arguments)]
use super::*;
use coglet_hub::build::operator::OperatorAuthority;
use serde_json::Value;

fn snapshot(root: &Path) -> Value {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let tables = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND (name LIKE 'promotion_%' OR name LIKE 'policy_%' OR name LIKE 'optimizer_%' OR name LIKE 'build_%' OR name='audit') ORDER BY name").unwrap()
        .query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    let mut result = serde_json::Map::new();
    for table in tables {
        let mut query = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = query.column_count();
        let values = query
            .query_map([], |r| {
                (0..columns)
                    .map(|i| {
                        use rusqlite::types::ValueRef;
                        Ok(match r.get_ref(i)? {
                            ValueRef::Null => json!(null),
                            ValueRef::Integer(v) => json!({"integer":v}),
                            ValueRef::Real(v) => json!({"real":v}),
                            ValueRef::Text(v) => json!({"text":hex::encode(v)}),
                            ValueRef::Blob(v) => {
                                json!({"blob_sha256":super::super::hash(v),"bytes":v.len()})
                            }
                        })
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        result.insert(table, json!(values));
    }
    Value::Object(result)
}
fn retain(mode: u8, stage: &str, value: &Value) {
    let dir = evidence_directory("audit").join(format!("mode-{mode}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{stage}.json")),
        serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
}
async fn receiver_unchanged(
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
) {
    let current = handler
        .installed_patch_basis(basis.target(), reader)
        .await
        .unwrap();
    assert_eq!(current.applied(), basis.applied());
    assert_eq!(current.files(), basis.files());
}

pub(super) async fn before_propose(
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
    let before = snapshot(root);
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    for action in [
        "SELECT RAISE(ABORT,'native audit fault')",
        "SELECT RAISE(IGNORE)",
    ] {
        db.execute_batch(&format!("CREATE TRIGGER native_audit_fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.correlation_id')='{}' BEGIN {action}; END;", proposal["correlation_id"].as_str().unwrap())).unwrap();
        let result = k
            .promotion_request(
                caller.clone(),
                wire::encode(proposal).unwrap(),
                authority.clone(),
            )
            .await;
        if action.contains("ABORT") {
            assert!(
                matches!(&result, Err(coglet_hub::Error::Storage(e)) if e.to_string().contains("native audit fault")),
                "exact injected trigger must be reached: {result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(coglet_hub::Error::Unavailable)),
                "zero-row audit refusal: {result:?}"
            );
        }
        assert_eq!(
            snapshot(root),
            before,
            "audit failure must roll back ALL admission custody"
        );
        receiver_unchanged(handler, reader, basis).await;
        retain(
            mode,
            if action.contains("ABORT") {
                "abort"
            } else {
                "ignore"
            },
            &before,
        );
        db.execute_batch("DROP TRIGGER native_audit_fault;")
            .unwrap();
    }
}

pub(super) async fn after_propose(
    k: &Kernel,
    root: &Path,
    hub: iroh::EndpointId,
    handler: &DeviceHandler,
    reader: &Scope,
    basis: &coglet_runtime::InstalledPatchBasis,
    authority: &Arc<OperatorAuthority>,
    caller: &PromotionCaller,
    proposal: &Value,
    response: &Value,
    policy: &Value,
    mode: u8,
) -> bool {
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let mut rejected = proposal.clone();
    rejected["correlation_id"] = json!("d1".repeat(16));
    rejected["expected_generation"] = json!(basis.applied_generation() + 1);
    let reject = k
        .promotion_request(
            caller.clone(),
            wire::encode(&rejected).unwrap(),
            authority.clone(),
        )
        .await
        .unwrap();
    assert_eq!(wire::decode(&reject).unwrap()["error"]["code"], "conflict");
    let before = snapshot(root);
    let recovered = Kernel::open(root, hub, Arc::new(|| Some(super::super::NOW))).unwrap();
    for (request, expected) in [
        (proposal, wire::encode(response).unwrap()),
        (&rejected, reject),
    ] {
        let raw = wire::encode(request).unwrap();
        let saved: (Vec<u8>, String, Vec<u8>) = db.query_row("SELECT input,context,response FROM promotion_receipts WHERE actor=?1 AND target=?2 AND id=?3", rusqlite::params![caller.actor,basis.target(),request["correlation_id"].as_str().unwrap()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(saved.0, raw);
        assert_eq!(
            serde_json::from_str::<Value>(&saved.1).unwrap(),
            serde_json::to_value(caller).unwrap()
        );
        assert_eq!(saved.2, expected);
        assert_eq!(
            recovered
                .promotion_request(caller.clone(), raw, authority.clone())
                .await
                .unwrap(),
            expected
        );
        let mut foreign = caller.clone();
        foreign.ticket.as_mut().unwrap().revision += 1;
        let conflict = recovered
            .promotion_request(foreign, wire::encode(request).unwrap(), authority.clone())
            .await
            .unwrap();
        assert_eq!(
            wire::decode(&conflict).unwrap()["error"]["code"],
            "conflict"
        );
    }
    assert_eq!(
        snapshot(root),
        before,
        "cached receipt replay adds no audit or effect"
    );
    let audit: String = db.query_row("SELECT record FROM audit WHERE json_extract(record,'$.correlation_id')=?1 AND json_extract(record,'$.operation')='propose'", [proposal["correlation_id"].as_str().unwrap()], |r| r.get(0)).unwrap();
    let audit: Value = serde_json::from_str(&audit).unwrap();
    let refs = audit["evidence_refs"].as_array().unwrap();
    assert!(
        refs.iter()
            .any(|v| v == &json!(caller.ticket.as_ref().unwrap().evidence_ref))
    );
    for report in authority.reports() {
        assert!(refs.iter().any(|v| v == &json!(report.evidence_ref)));
    }
    receiver_unchanged(handler, reader, basis).await;
    retain(
        mode,
        "receipts",
        &json!({"snapshot":before,"proposal":proposal,"accepted":response,"rejected":rejected,"admission_audit":audit,"limitation":"native replay with dev-only tool CI provisioning; digest inventory omits raw blob bytes"}),
    );
    if mode != 11 {
        return false;
    }
    let mut next = policy.clone();
    next["revision"] = json!("b2".repeat(16));
    db.execute_batch("CREATE TRIGGER native_install_fault BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='operator.policy_install' BEGIN SELECT RAISE(ABORT,'native install audit fault'); END;").unwrap();
    assert!(matches!(
        k.install_policy(
            wire::encode(&next).unwrap(),
            Some(policy["revision"].as_str().unwrap().into())
        )
        .await,
        Err(coglet_hub::Error::Storage(_))
    ));
    assert_eq!(snapshot(root), before);
    db.execute_batch("DROP TRIGGER native_install_fault;")
        .unwrap();
    let mut other = policy.clone();
    other["revision"] = json!("b3".repeat(16));
    let predecessor = policy["revision"].as_str().unwrap().to_owned();
    let (left, right) = tokio::join!(
        k.install_policy(wire::encode(&next).unwrap(), Some(predecessor.clone())),
        recovered.install_policy(wire::encode(&other).unwrap(), Some(predecessor.clone()))
    );
    let winner = match (&left, &right) {
        (Ok(()), Err(coglet_hub::Error::Conflict(_))) => &next,
        (Err(coglet_hub::Error::Conflict(_)), Ok(())) => &other,
        _ => panic!("exactly one independent policy CAS winner: {left:?} {right:?}"),
    };
    let (current, document, previous): (String,Vec<u8>,Option<String>) = db.query_row("SELECT c.revision,p.document,p.predecessor FROM policy_current c JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision WHERE c.target=?1", [basis.target()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(current, winner["revision"].as_str().unwrap());
    assert_eq!(document, wire::encode(winner).unwrap());
    assert_eq!(previous.as_deref(), Some(predecessor.as_str()));
    assert_eq!(
        db.query_row("SELECT count(*) FROM policy_revisions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT state FROM promotion_proposals WHERE id=?1",
            [response["result"]["proposal_id"].as_str().unwrap()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "invalidated"
    );
    let after = snapshot(root);
    assert_eq!(
        after["audit"].as_array().unwrap().len(),
        before["audit"].as_array().unwrap().len() + 1
    );
    drop(recovered);
    let _reopened = Kernel::open(root, hub, Arc::new(|| Some(super::super::NOW))).unwrap();
    assert_eq!(snapshot(root), after);
    receiver_unchanged(handler, reader, basis).await;
    retain(
        mode,
        "cas",
        &json!({"before":before,"after":after,"winner":winner}),
    );
    true
}
