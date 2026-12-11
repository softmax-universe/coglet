//! Storage-validator fixtures only. Direct SQL here is NOT authenticated import,
//! consumer execution, signing, peering, enrollment or publication proof.
use super::{
    agreement::{check_completion_evidence, retained_pin},
    *,
};
use coglet_runtime::browser_work::BrowserCompletionEvidence;
fn fixture() -> (Connection, Value, Value) {
    let db = Connection::open_in_memory().unwrap();
    crate::work_router::initialize(&db).unwrap();
    let b = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: format!("coglet:{}", "b".repeat(64)),
        wasm_sha256: "c".repeat(64),
        browser_adapter: format!("surface:{}", "d".repeat(64)),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: coglet_types_current::browser_work::BROWSER_PIN.into(),
        generation: 1,
    };
    let p = json!({"request":"1".repeat(32),"owner":format!("coglet:{}","a".repeat(64)),"executor":b.browser_executor,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":1000,"kind":"do","app":"browser","text":"open https://example.com/"});
    let reg = json!({"revision":"e".repeat(64),"code_generation":1,"delegation_generation":2,"router":"fixture","device":"fixture"});
    db.execute(
        "INSERT INTO work_browser_bindings VALUES('x','1',?1,?2)",
        params![
            serde_json::to_string(&b).unwrap(),
            serde_json::to_string(&reg).unwrap()
        ],
    )
    .unwrap();
    db.execute("INSERT INTO work_browser_heads VALUES('x','1',1)", [])
        .unwrap();
    db.execute(
        "INSERT INTO work_browser_items VALUES('executor',?1,'x','1',?2)",
        params![p["request"].as_str().unwrap(), digest(&p).unwrap()],
    )
    .unwrap();
    db.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline) VALUES('executor',?1,'x',?2,?3,'assigned','fixture','1000','1000')",params![p["request"].as_str().unwrap(),digest(&p).unwrap(),serde_json::to_string(&p).unwrap()]).unwrap();
    let mut report = tuple(&p).unwrap();
    report["status"] = json!("succeeded");
    report["summary"] = json!(coglet_types_current::browser_work::SUMMARY);
    let op = |name: &str, id: &str| json!({"action_id":id.repeat(32),"operation":name,"accepted":true,"status":"succeeded","grant_epoch":4,"policy":"AllowedByAuthenticatedAdapter","tab_id":9});
    let evidence = json!({"tuple":tuple(&p).unwrap(),"request_digest":digest(&p).unwrap(),"binding":b,"revision":reg["revision"],"code_generation":1,"delegation_generation":2,"open":op("browser.open","4"),"keep":op("browser.keep","5")});
    (db, report, evidence)
}
#[test]
fn browser_joined_storage_requires_both_exact_successes_and_original_binding() {
    let cases: [(&str, Value); 8] = [
        ("/request_digest", json!("f".repeat(64))),
        ("/tuple/epoch", json!(2)),
        ("/binding/generation", json!(2)),
        ("/keep/status", json!("failed")),
        ("/keep/tab_id", json!(10)),
        ("/keep/action_id", json!("4".repeat(32))),
        ("/open/grant_epoch", json!(0)),
        ("/open/policy", json!("Unattested")),
    ];
    for mutation in std::iter::once(None).chain(cases.iter().map(Some)) {
        let (mut db, report, mut evidence) = fixture();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(matches!(
            check_joined(&tx, WorkRole::Executor, &"1".repeat(32), &report),
            Err(Error::Unavailable)
        ));
        if let Some((path, value)) = mutation {
            *evidence.pointer_mut(path).unwrap() = value.clone();
        }
        tx.execute(
            "INSERT INTO work_browser_receipts VALUES('executor',?1,?2,?3)",
            params![
                "1".repeat(32),
                evidence["request_digest"].as_str().unwrap(),
                serde_json::to_string(&evidence).unwrap()
            ],
        )
        .unwrap();
        let result = check_joined(&tx, WorkRole::Executor, &"1".repeat(32), &report);
        assert_eq!(
            result.is_ok(),
            mutation.is_none(),
            "{mutation:?}: {result:?}"
        );
        let mut leaking = report.clone();
        leaking["summary"] = json!("https://private.example/");
        assert!(check_joined(&tx, WorkRole::Executor, &"1".repeat(32), &leaking).is_err());
    }
}
#[test]
fn browser_joined_receipts_and_operation_id_tombstones_are_immutable() {
    let (db, report, evidence) = fixture();
    db.execute(
        "INSERT INTO work_browser_receipts VALUES('executor',?1,'digest',?2)",
        params![
            report["request"].as_str().unwrap(),
            serde_json::to_string(&evidence).unwrap()
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO work_browser_operations VALUES('consumer','action','request','digest')",
        [],
    )
    .unwrap();
    for sql in [
        "DELETE FROM work_browser_receipts",
        "UPDATE work_browser_receipts SET body='{}'",
        "DELETE FROM work_browser_operations",
        "UPDATE work_browser_operations SET request='other'",
        "INSERT INTO work_browser_operations VALUES('consumer','action','other','digest')",
    ] {
        assert!(db.execute(sql, []).is_err(), "{sql}");
    }
}

#[test]
fn browser_completion_projection_binds_original_without_browser_content() {
    let (db, report, evidence) = fixture();
    let original: String = db
        .query_row("SELECT body FROM work_router_items", [], |row| row.get(0))
        .unwrap();
    let original: Value = serde_json::from_str(&original).unwrap();
    let (binding, registration) =
        retained_pin(&db, WorkRole::Executor, report["request"].as_str().unwrap()).unwrap();
    let correlation = "6".repeat(32);
    let projection = json!({
        "request_digest": evidence["request_digest"],
        "correlation_id": correlation,
        "binding": binding,
        "revision": registration["revision"],
        "code_generation": registration["code_generation"],
        "delegation_generation": registration["delegation_generation"],
        "open_arguments_sha256": digest(&json!({"url":"https://example.com/","task_label":"Face browser"})).unwrap(),
        "open": {
            "action_id": evidence["open"]["action_id"],
            "grant_epoch": 4,
        },
        "keep": {
            "action_id": evidence["keep"]["action_id"],
            "grant_epoch": 4,
        }
    });
    let validate = |data: Value| {
        let data = BrowserCompletionEvidence::decode(data).map_err(|_| Error::Invalid)?;
        check_completion_evidence(&original, &correlation, &binding, &registration, &data)
    };
    assert!(validate(projection.clone()).is_ok());
    for (pointer, value) in [
        ("/request_digest", json!("b".repeat(64))),
        ("/correlation_id", json!("7".repeat(32))),
        ("/binding/generation", json!(2)),
        ("/revision", json!("f".repeat(64))),
        ("/code_generation", json!(2)),
        ("/delegation_generation", json!(3)),
        ("/open_arguments_sha256", json!("c".repeat(64))),
        ("/keep/grant_epoch", json!(5)),
        ("/keep/action_id", projection["open"]["action_id"].clone()),
    ] {
        let mut modified = projection.clone();
        *modified.pointer_mut(pointer).unwrap() = value;
        assert!(validate(modified).is_err(), "{pointer}");
    }
    let mut positional = projection.clone();
    positional["open"] = json!([
        projection["open"]["action_id"],
        projection["open"]["grant_epoch"],
    ]);
    assert!(validate(positional).is_err());
    for field in [
        "url",
        "dom",
        "snapshot",
        "tab_id",
        "arguments_sha256",
        "error",
    ] {
        let mut modified = projection.clone();
        modified["open"][field] = json!("must not cross the receiver boundary");
        assert!(validate(modified).is_err(), "{field}");
    }
}

#[test]
fn browser_receiver_ack_rejects_mismatched_retained_delivery() {
    let (mut db, report, _) = fixture();
    let request = report["request"].as_str().unwrap();
    let source = format!("surface:{}", "e".repeat(64));
    let event = json!({
        "source": source,
        "kind": "intent.report",
        "seq": 4,
        "logical_time": 5,
        "correlation_id": "6".repeat(32),
        "payload": report,
    });
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT INTO work_browser_deliveries VALUES('origin',?1,?2,'3',?3)",
        params![request, source, event.to_string()],
    )
    .unwrap();
    let ack = json!({
        "source": source,
        "grant_epoch": 3,
        "correlation": event["correlation_id"],
        "event_sha256": coglet_runtime::digest(&coglet_runtime::cbor(&event).unwrap()),
    });
    let validate = |ack: &Value| {
        super::super::browser_delivery::check_ack_in(&tx, WorkRole::Origin, request, ack, true)
    };
    assert!(validate(&ack).is_ok());
    // A valid report ACK cannot stand in for a missing assignment delivery.
    assert!(
        super::super::browser_delivery::check_ack_in(&tx, WorkRole::Executor, request, &ack, true,)
            .is_err()
    );
    for (field, wrong) in [
        ("source", json!(format!("surface:{}", "f".repeat(64)))),
        ("grant_epoch", json!(4)),
        ("correlation", json!("7".repeat(32))),
        ("event_sha256", json!("b".repeat(64))),
    ] {
        let mut altered = ack.clone();
        altered[field] = wrong;
        assert!(validate(&altered).is_err(), "{field}");
    }
}
