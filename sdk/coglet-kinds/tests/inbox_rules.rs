use coglet_kinds::contract::{Inbox, InboxQuery, InboxReply, InboxRules, Outcome};
use coglet_kinds::inbox::conformance;
use serde_json::json;

#[test]
fn reusable_live_rules_check_detects_ignored_updates() {
    let next = InboxRules {
        content: json!({"label": "review"}),
    };
    let mut current = InboxRules::default();
    conformance::check_rules(
        |message| {
            let Inbox::Ask { id, query } = message else {
                panic!("expected request")
            };
            if let InboxQuery::SetRules { rules } = query {
                current = rules;
            }
            Inbox::Answer {
                id,
                result: Outcome::Ok(InboxReply::Rules {
                    rules: current.clone(),
                }),
            }
        },
        next.clone(),
    )
    .unwrap();
    assert!(
        conformance::check_rules(
            |message| {
                let Inbox::Ask { id, .. } = message else {
                    panic!("expected request")
                };
                Inbox::Answer {
                    id,
                    result: Outcome::Ok(InboxReply::Rules {
                        rules: InboxRules::default(),
                    }),
                }
            },
            next
        )
        .is_err()
    );
}
