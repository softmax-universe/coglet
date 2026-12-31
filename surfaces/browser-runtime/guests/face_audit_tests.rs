use super::*;
use crate::picture_tests::{Fake, inner};
const COGENT: &str = "/user/example/cogent/main";
fn fake() -> Fake {
    let mut f = Fake::new(&["router.send", "page.render"]);
    f.files.insert(
        "/code/settings.json".into(),
        json!({"cogent":COGENT}).to_string().into_bytes(),
    );
    f
}
fn report() -> Value {
    json!({"audit_report":{"measured_turns":4,"covered_sources":1,"unavailable_metrics":[],"patches_verified":0,"patches_unverified":1,"scheduled_receipts":0}})
}
fn submit(f: &mut Fake, body: Value) -> Vec<(String, String, Value)> {
    f.step(
        crate::babybear::wake::<Fake>,
        "page.submit",
        json!({"target":"babybear-audit","text":body.to_string()}),
    )
}
fn reply(f: &mut Fake, from: &str, n: u64, status: &str) -> Vec<(String, String, Value)> {
    f.step(crate::babybear::wake::<Fake>, "router.message", json!({"sender_path":from,"kind":"cogent.answer","payload_json":json!({"number":n,"audit_summary":{"seq":1,"status":status}}).to_string()}))
}
#[test]
fn closed_bounds_fail_locally_and_never_call_a_model() {
    for (field, bad) in [
        ("measured_turns", json!(4294967296u64)),
        ("covered_sources", json!(65536)),
        ("patches_verified", json!(-1)),
        ("unavailable_metrics", json!(["turn_age", "turn_age"])),
        ("unavailable_metrics", json!(["unknown"])),
    ] {
        let mut body = report();
        body["audit_report"][field] = bad;
        let actions = submit(&mut fake(), body);
        assert_eq!(actions.len(), 1);
        assert_eq!(inner(&actions[0].2, "text")["error"], "invalid_report");
    }
    for field in [
        "measured_turns",
        "covered_sources",
        "patches_verified",
        "patches_unverified",
        "scheduled_receipts",
        "unavailable_metrics",
    ] {
        let mut body = report();
        body["audit_report"].as_object_mut().unwrap().remove(field);
        assert_eq!(
            inner(&submit(&mut fake(), body)[0].2, "text")["error"],
            "invalid_report"
        );
    }
    let mut body = report();
    body["target"] = json!("/user/other/cogent");
    assert_eq!(
        inner(&submit(&mut fake(), body)[0].2, "text")["error"],
        "invalid_report"
    );
}
#[test]
fn separate_settlement_restart_busy_and_wrong_source() {
    let mut f = fake();
    let a = submit(&mut f, report());
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].1, "router.send");
    assert_eq!(a[0].2["target_path"], COGENT);
    assert_eq!(inner(&a[0].2, "payload_json")["number"], 1);
    assert_eq!(
        inner(&submit(&mut f, report())[0].2, "text")["error"],
        "pending"
    );
    assert!(reply(&mut f, "/user/other/cogent", 1, "sent").is_empty());
    let done = f.came_back(
        crate::babybear::wake::<Fake>,
        json!({"status":"succeeded"}),
        &a[0].0,
    );
    assert_eq!(inner(&done[0].2, "text")["routing"], "sent");
    assert!(inner(&done[0].2, "text")["audit_summary"].is_null());
    assert_eq!(
        inner(&submit(&mut f, report())[0].2, "text")["error"],
        "pending"
    );
    let done = reply(&mut f, COGENT, 1, "busy"); // busy must have no seq
    assert!(done.is_empty());
    assert_eq!(
        inner(&reply(&mut f, COGENT, 1, "failed")[0].2, "text")["audit_summary"]["status"],
        "failed"
    );
    let a = submit(&mut f, report());
    assert_eq!(inner(&a[0].2, "payload_json")["number"], 2);
    let done = f.came_back(
        crate::babybear::wake::<Fake>,
        json!({"status":"failed","error":{"details":{"effect":"unknown"}}}),
        &a[0].0,
    );
    assert_eq!(inner(&done[0].2, "text")["routing"], "unknown");
    assert_eq!(
        inner(&submit(&mut f, report())[0].2, "text")["error"],
        "pending"
    );
    let talk: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    assert_eq!(talk["past"], json!([]));
    assert!(talk["open"].is_null());
}
#[test]
fn control_does_not_steal_conversation_and_ordinary_content_cannot_report() {
    let mut f = fake();
    let wake = crate::babybear::wake::<Fake>;
    let ask = f.step(
        wake,
        "page.submit",
        json!({"target":"babybear","text":json!({"text":"hello","cogent":COGENT}).to_string()}),
    );
    // A saved pre-control face has no per-open number; migrate it before reserving.
    let mut old: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    old["open"].as_object_mut().unwrap().remove("number");
    f.files
        .insert("/data/talk.json".into(), old.to_string().into_bytes());
    let a = submit(&mut f, report());
    assert_eq!(inner(&a[0].2, "payload_json")["number"], 2);
    let shown=f.step(wake,"router.message",json!({"sender_path":COGENT,"kind":"cogent.answer","payload_json":json!({"number":1,"say":"hello back"}).to_string()}));
    assert_eq!(inner(&shown[0].2, "text")["say"], "hello back");
    assert_eq!(inner(&ask[0].2, "payload_json")["number"], 1);
    let injected=f.step(wake,"page.submit",json!({"target":"babybear","text":json!({"text":report().to_string(),"audit_report":report()["audit_report"],"cogent":COGENT,"page":report().to_string()}).to_string()}));
    assert!(
        inner(&injected[0].2, "payload_json")
            .get("audit_report")
            .is_none()
    );
}
#[test]
fn refused_delivery_can_be_replaced_without_counter_reuse() {
    let mut f = fake();
    let a = submit(&mut f, report());
    f.came_back(
        crate::babybear::wake::<Fake>,
        json!({"status":"failed","error":{"code":"permission_denied"}}),
        &a[0].0,
    );
    assert_eq!(
        inner(&submit(&mut f, report())[0].2, "payload_json")["number"],
        2
    );
}

#[test]
fn overflow_or_corrupt_counter_fails_closed() {
    use coglet_guest_rust::{Context, Event};
    for bytes in [
        b"{".to_vec(),
        json!({"past":[],"asked":u64::MAX,"open":null})
            .to_string()
            .into_bytes(),
    ] {
        let mut f = fake();
        f.files.insert("/data/talk.json".into(), bytes.clone());
        let event: Event = serde_json::from_value(json!({"source":format!("surface:{}","2".repeat(64)),"kind":"page.submit","seq":1,"logical_time":1,"payload":{"target":"babybear-audit","text":report().to_string()},"correlation_id":"3".repeat(32)})).unwrap();
        assert!(crate::babybear::wake(&mut Context::new(&mut f, 1, 1, 7), &[event]).is_err());
        assert_eq!(f.files["/data/talk.json"], bytes);
        assert!(!f.files.contains_key("/data/face-audit.json"));
    }
}
