//! Actual Store reads against explicit structural SQL fixtures. These records
//! are NOT signatures, runtime admission, provider destinations or effect proof.
use super::*;
use rusqlite::params;

fn stored(action: &Value, accepted: bool, capability: &str) -> Store {
    let store = Store::open(":memory:").unwrap();
    store.db.execute("INSERT INTO work_adapter_actions(coglet,id,surface,grant_epoch,capability,correlation,envelope,envelope_digest,witness_digest,accepted,receipt,request) VALUES(?1,?2,'fixture-source',1,?3,'fixture-correlation',?4,'fixture-digest','fixture-witness',?5,'{}',?2)",
        params!["fixture-owner", "a".repeat(32), capability,
            json!({"act":{"action":action}}).to_string(), i64::from(accepted)]).unwrap();
    store
}
fn action() -> Value {
    json!({"id":"a".repeat(32),"coglet":"fixture-owner","capability":"intent.request",
        "args":{"request":"a".repeat(32),"owner":"fixture-owner","executor":"fixture-executor",
            "kind":"do","app":"browser","text":"PRIVATE_CANARY"}})
}
#[test]
fn administrator_reconstructs_only_accepted_original_store_action_for_exact_pair() {
    let expected = action();
    let store = stored(&expected, true, "intent.request");
    assert_eq!(
        administrator_stored_action(&store, "fixture-owner", "fixture-executor", &"a".repeat(32))
            .unwrap(),
        expected
    );
    for (owner, executor, id) in [
        ("other-owner", "fixture-executor", "a".repeat(32)),
        ("fixture-owner", "other-executor", "a".repeat(32)),
        ("fixture-owner", "fixture-executor", "b".repeat(32)),
    ] {
        assert!(administrator_stored_action(&store, owner, executor, &id).is_err());
    }
    // Lookup does not alter the ledger or manufacture a replacement action.
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM work_adapter_actions", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(
        store
            .db
            .execute("UPDATE work_adapter_actions SET accepted=0", [])
            .is_err()
    );
}
#[test]
fn administrator_refuses_rejected_capability_and_mismatched_store_envelopes() {
    let expected = action();
    for (accepted, capability) in [(false, "intent.request"), (true, "intent.cancel")] {
        let store = stored(&expected, accepted, capability);
        assert!(
            administrator_stored_action(
                &store,
                "fixture-owner",
                "fixture-executor",
                &"a".repeat(32)
            )
            .is_err()
        );
    }
    for field in ["id", "coglet", "capability"] {
        let mut wrong = expected.clone();
        wrong[field] = json!("other");
        let store = stored(&wrong, true, "intent.request");
        assert!(
            administrator_stored_action(
                &store,
                "fixture-owner",
                "fixture-executor",
                &"a".repeat(32)
            )
            .is_err(),
            "{field}"
        );
    }
    for field in ["request", "owner", "executor", "kind", "app"] {
        let mut wrong = expected.clone();
        wrong["args"][field] = json!("other");
        let store = stored(&wrong, true, "intent.request");
        assert!(
            administrator_stored_action(
                &store,
                "fixture-owner",
                "fixture-executor",
                &"a".repeat(32)
            )
            .is_err(),
            "args.{field}"
        );
    }
}
