//! Storage-validator fixtures only. Direct SQL here is NOT authenticated import,
//! consumer execution, signing, peering, enrollment or publication proof.
use super::*;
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
