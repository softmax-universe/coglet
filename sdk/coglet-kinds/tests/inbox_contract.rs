use coglet_kinds::contract::{
    Contract, Declared, Failure, INBOX, Inbox, InboxQuery, InboxReply, InboxRules, Outcome, Role,
};
use coglet_kinds::inbox::conformance;
use serde_json::json;

#[test]
fn registry_and_composite_failure() {
    assert_eq!(
        Contract::of(&Declared {
            contract: "inbox".into(),
            version: 1
        }),
        Some(&INBOX)
    );
    assert!(
        Contract::of(&Declared {
            contract: "inbox".into(),
            version: 2
        })
        .is_none()
    );
    assert!(INBOX.has_history());
    assert_eq!(INBOX.role("inbox.ask"), Some(Role::Open));
    assert_eq!(INBOX.role("inbox.answer"), Some(Role::Close));
    assert_eq!(INBOX.role("inbox.unknown"), None);
    let failure = Failure {
        code: "unavailable".into(),
        message: "no member".into(),
        retryable: true,
    };
    let (kind, body) = INBOX.failed("r1", failure.clone());
    assert_eq!(
        serde_json::from_value::<Inbox>(json!({"kind":kind,"body":body})).unwrap(),
        Inbox::Answer {
            id: "r1".into(),
            result: Outcome::Error(failure)
        }
    );
}

#[test]
fn wire_defaults_and_forward_fields() {
    let message: Inbox = serde_json::from_value(json!({
        "kind":"inbox.ask", "body":{"id":"r1","query":{"op":"list","future":true}}
    }))
    .unwrap();
    assert_eq!(
        message,
        Inbox::Ask {
            id: "r1".into(),
            query: InboxQuery::List {
                after: None,
                limit: 100
            }
        }
    );
    assert_eq!(
        serde_json::to_value(message).unwrap(),
        json!({
            "kind":"inbox.ask", "body":{"id":"r1","query":{"op":"list","limit":100}}
        })
    );
    let rules: InboxRules = serde_json::from_value(json!({"future":1})).unwrap();
    assert_eq!(rules, InboxRules::default());
    let put: InboxQuery =
        serde_json::from_value(json!({"op":"put","entry":{"id":"e1","content":null}})).unwrap();
    assert_eq!(
        serde_json::to_value(put).unwrap(),
        json!({"op":"put","entry":{"id":"e1","content":null}})
    );
    for invalid in [
        json!({"op":"unknown"}),
        json!({"op":"get"}),
        json!({"op":"put","entry":{"id":"x"}}),
    ] {
        assert!(serde_json::from_value::<InboxQuery>(invalid).is_err());
    }
}

#[test]
fn every_operation_round_trips() {
    let queries = [
        json!({"op":"put","entry":{"id":"e","content":{},"labels":["todo"]}}),
        json!({"op":"get","entry_id":"e"}),
        json!({"op":"list","after":"e","limit":1}),
        json!({"op":"remove","entry_id":"e"}),
        json!({"op":"get_rules"}),
        json!({"op":"set_rules","rules":{"content":{"sort":"id"}}}),
    ];
    for query in queries {
        let wire = json!({"kind":"inbox.ask","body":{"id":"r","query":query}});
        let decoded: Inbox = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
    }
    for reply in [
        json!({"type":"entry","entry":null}),
        json!({"type":"entries","entries":[]}),
        json!({"type":"removed","existed":false}),
        json!({"type":"rules","rules":{"content":{}}}),
    ] {
        let wire = json!({"kind":"inbox.answer","body":{"id":"r","result":{"ok":reply}}});
        let decoded: Inbox = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
    }
}

#[test]
fn reusable_suite_drives_a_dispatcher_and_rejects_wrong_answers() {
    let mut entries = std::collections::BTreeMap::new();
    let mut rules = InboxRules::default();
    conformance::check(|message| {
        let Inbox::Ask { id, query } = message else {
            panic!("expected request")
        };
        let reply = match query {
            InboxQuery::Put { entry } => {
                entries.insert(entry.id.clone(), entry.clone());
                InboxReply::Entry { entry: Some(entry) }
            }
            InboxQuery::Get { entry_id } => InboxReply::Entry {
                entry: entries.get(&entry_id).cloned(),
            },
            InboxQuery::List { after, limit } => InboxReply::Entries {
                entries: entries
                    .values()
                    .filter(|e| after.as_ref().is_none_or(|a| e.id > *a))
                    .take(limit as usize)
                    .cloned()
                    .collect(),
            },
            InboxQuery::Remove { entry_id } => InboxReply::Removed {
                existed: entries.remove(&entry_id).is_some(),
            },
            InboxQuery::GetRules => InboxReply::Rules {
                rules: rules.clone(),
            },
            InboxQuery::SetRules { rules: next } => {
                rules = next;
                InboxReply::Rules {
                    rules: rules.clone(),
                }
            }
        };
        Inbox::Answer {
            id,
            result: Outcome::Ok(reply),
        }
    })
    .unwrap();
    assert!(
        conformance::check(|_| Inbox::Answer {
            id: "wrong".into(),
            result: Outcome::Ok(InboxReply::Removed { existed: false })
        })
        .is_err()
    );
}
