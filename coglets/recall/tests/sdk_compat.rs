use coglet_memory::recall::{Diff, Outcome};
use coglet_recall::commands::Reply;
use serde_json::json;

#[test]
fn sdk_diff_outcomes_round_trip_as_guest_replies() {
    for (now, expected) in [(Some("empty".into()), json!("empty")), (None, json!(null))] {
        let reply = Reply::try_from(Outcome::Diff(Some(Diff {
            thing: "chest".into(),
            was: "full".into(),
            now,
        })))
        .unwrap();
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            value,
            json!({"result":"diff","diff":{
            "thing":"chest","was":"full","now":expected}})
        );
        assert_eq!(serde_json::from_value::<Reply>(value).unwrap(), reply);
    }
    let reply = Reply::try_from(Outcome::Diff(None)).unwrap();
    assert_eq!(
        serde_json::to_value(&reply).unwrap(),
        json!({"result":"diff","diff":null})
    );
}
