//! Invented-data cancellation regressions through the guest wake path.
use super::*;

#[test]
fn cancel_before_model_handover_blocks_late_disclosure() {
    for kind in ["cogent.ask", "babybear.ask"] {
        let mut f = Fake::setup();
        f.wake_owner(json!({"number":1,"ask":{"text":"Fill a form","chrome":{"tasks":true,"form":form(&["birthday"])}}}));
        let id = f.actions.remove(0).id;
        // A different face and an ordinary question on this face must survive cancellation.
        let mut talk: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
        let mut other = talk["waiting"][0].clone();
        other["id"] = json!("other-form");
        other["from"] = json!("/faces/other");
        talk["waiting"].as_array_mut().unwrap().push(other);
        talk["waiting"].as_array_mut().unwrap().push(json!({"id":"weather","said":"Weather?","from":"/faces/owner","number":8,"chrome":false}));
        f.files
            .insert("/data/talk.json".into(), talk.to_string().into_bytes());
        let mut e = event();
        e.payload = serde_json::from_value(json!({"sender_path":"/faces/owner","kind":kind,"payload_json":json!({"number":2,"ask":{"text":"Cancel."}}).to_string()})).unwrap();
        f.run(|ctx| crate::cogent::wake(ctx, &[e]).unwrap());
        f.no_model();
        let replies = f.messages();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["number"], 2);
        assert_eq!(replies[0].1["form_details_waiting"], false);
        Fake::says(&replies[0].1, "cancelled");
        let row = |id: &str, text: &str| json!({"id":format!("row-{id}"),"event":{"payload":{"id":id,"result":{"payload_json":json!({"text":text}).to_string()}}}});
        f.files.insert(
            "/data/inbox.jsonl".into(),
            format!("{}\n", row(&id, "CHROME_TASK: Fill the form.")).into_bytes(),
        );
        let mut e = event();
        e.kind = "runtime.inbox".into();
        f.run(|ctx| crate::cogent::wake(ctx, &[e]).unwrap());
        assert!(f.actions.is_empty());
        f.closed();
        for text in [
            owner_values(false),
            "{1990-02-03".into(),
            "```json\n1990-02-03\n```".into(),
            "{\"keep\":true}".into(),
        ] {
            Fake::says(&f.local_answer(&text), "no longer pending");
        }
        // The rejected handover and late answers neither enter history nor consume other waits.
        let talk: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
        assert_eq!(talk["waiting"].as_array().unwrap().len(), 2);
        assert_eq!(talk["tasks"], json!([]));
        assert_eq!(talk["past"], json!([]));
        f.files.insert(
            "/data/inbox.jsonl".into(),
            format!("{}\n", row("weather", "Sunny")).into_bytes(),
        );
        let mut e = event();
        e.kind = "runtime.inbox".into();
        f.run(|ctx| crate::cogent::wake(ctx, &[e]).unwrap());
        let replies = f.messages();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["number"], 8);
        assert_eq!(replies[0].1["say"], "Sunny");
    }
}

#[test]
fn pictured_cancel_closes_pending_and_model_handover_forms_without_model_actions() {
    for handover in [false, true] {
        let mut f = Fake::setup();
        if handover {
            f.wake_owner(json!({"number":1,"ask":{"text":"Fill a form",
                "chrome":{"tasks":true,"form":form(&["birthday"])}}}));
        } else {
            f.start(form(&["birthday"]));
        }
        f.actions.clear();
        f.wake_owner(json!({"number":2,"ask":{"text":"Cancel.",
            "image":{"type":"image/jpeg","data":"/9j/SECRET00"}}}));
        f.no_model();
        let replies = f.messages();
        assert_eq!(replies.len(), 1);
        Fake::says(&replies[0].1, "cancelled");
        assert_eq!(replies[0].1["number"], 2);
        assert_eq!(replies[0].1["form_details_waiting"], false);
        f.closed();
        let talk: Value = f
            .files
            .get("/data/talk.json")
            .map(|b| serde_json::from_slice(b).unwrap())
            .unwrap_or_default();
        assert!(
            talk["waiting"]
                .as_array()
                .is_none_or(|rows| rows.is_empty())
        );
        assert!(
            !f.files
                .values()
                .any(|b| String::from_utf8_lossy(b).contains("SECRET"))
        );
    }
}

#[test]
fn page_seen_cancel_does_not_cancel_model_handover() {
    let mut f = Fake::setup();
    f.wake_owner(json!({"number":1,"ask":{"text":"Fill a form","chrome":{"tasks":true,"form":form(&["birthday"])}}}));
    f.actions.clear();
    f.wake_owner(json!({"number":2,"ask":{"text":"Cancel","seen":true}}));
    let talk: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    assert!(
        talk["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["form"].is_object())
    );
    assert!(!f.files.contains_key(STATE));
}
