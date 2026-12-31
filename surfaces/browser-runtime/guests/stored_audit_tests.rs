use crate::picture_tests::{Fake, inner};
use serde_json::{Value, json};
const PARENT: &str = "/user/example/cogent/main";
fn control(n: u64) -> Value {
    json!({"target":"babybear-audit","text":json!({"expected_number":n,"audit_report":{"measured_turns":4,"covered_sources":1,"unavailable_metrics":[],"patches_verified":0,"patches_unverified":1,"scheduled_receipts":0}}).to_string()})
}
fn restart(f: &Fake) -> Fake {
    // A new host instance, retaining only committed files, not session memory.
    let mut next = Fake::new(&["router.send"]);
    next.files = f.files.clone();
    next
}
#[test]
fn reconnect_cas_two_clients_replay_refusal_and_unknown_no_replay() {
    let wake = crate::audit_observer::wake::<Fake>;
    let mut f = Fake::new(&["router.send"]);
    f.files.insert(
        "/code/settings.json".into(),
        json!({"cogent":PARENT}).to_string().into_bytes(),
    );
    let a = f.step(wake, "page.submit", control(1));
    assert_eq!(a.len(), 1);
    assert_eq!(inner(&a[0].2, "payload_json")["number"], 1);
    f = restart(&f);
    assert!(f.step(wake, "page.submit", control(1)).is_empty());
    assert!(f.step(wake, "page.submit", control(2)).is_empty()); // pending, other tab
    f.came_back(
        wake,
        json!({"status":"failed","error":{"code":"permission_denied"}}),
        &a[0].0,
    );
    f = restart(&f);
    assert!(f.step(wake, "page.submit", control(1)).is_empty()); // stale tab
    let b = f.step(wake, "page.submit", control(2));
    assert_eq!(inner(&b[0].2, "payload_json")["number"], 2);
    assert!(f.step(wake, "page.submit", control(2)).is_empty()); // duplicate tab
    f.came_back(wake, json!({"status":"succeeded"}), &b[0].0);
    let response = |from: &str| json!({"sender_path":from,"kind":"cogent.answer","payload_json":json!({"number":2,"audit_summary":{"seq":1,"status":"sent"}}).to_string()});
    f.step(wake, "router.message", response("/user/other/cogent"));
    assert!(f.step(wake, "page.submit", control(3)).is_empty());
    f.step(wake, "router.message", response(PARENT));
    let c = f.step(wake, "page.submit", control(3));
    assert_eq!(inner(&c[0].2, "payload_json")["number"], 3);
    f.came_back(
        wake,
        json!({"status":"failed","error":{"details":{"effect":"unknown"}}}),
        &c[0].0,
    );
    f = restart(&f);
    for n in [3, 4, 100] {
        assert!(f.step(wake, "page.submit", control(n)).is_empty());
    }
    assert!(
        f.step(
            wake,
            "page.submit",
            json!({"target":"babybear","text":"hello"})
        )
        .is_empty()
    );
    let state: Value = serde_json::from_slice(&f.files["/data/talk.json"]).unwrap();
    assert_eq!(state["asked"], 3);
    assert!(state["open"].is_null());
}

#[test]
fn stored_control_requires_closed_complete_counts_and_exact_expectation() {
    let wake = crate::audit_observer::wake::<Fake>;
    for field in [
        "measured_turns",
        "covered_sources",
        "patches_verified",
        "patches_unverified",
        "scheduled_receipts",
        "unavailable_metrics",
    ] {
        let mut f = Fake::new(&["router.send"]);
        f.files.insert(
            "/code/settings.json".into(),
            json!({"cogent":PARENT}).to_string().into_bytes(),
        );
        let mut c = control(1);
        let mut body: Value = serde_json::from_str(c["text"].as_str().unwrap()).unwrap();
        body["audit_report"].as_object_mut().unwrap().remove(field);
        c["text"] = json!(body.to_string());
        assert!(f.step(wake, "page.submit", c).is_empty());
        assert!(!f.files.contains_key("/data/talk.json"));
    }
    for edit in ["missing", "wrong", "extra", "unknown_count"] {
        let mut f = Fake::new(&["router.send"]);
        f.files.insert(
            "/code/settings.json".into(),
            json!({"cogent":PARENT}).to_string().into_bytes(),
        );
        let mut c = control(1);
        let mut body: Value = serde_json::from_str(c["text"].as_str().unwrap()).unwrap();
        match edit {
            "missing" => {
                body.as_object_mut().unwrap().remove("expected_number");
            }
            "wrong" => body["expected_number"] = json!(2),
            "extra" => body["sender"] = json!("/user/example/audit-observer"),
            _ => body["audit_report"]["covered_sources"] = Value::Null,
        }
        c["text"] = json!(body.to_string());
        assert!(f.step(wake, "page.submit", c).is_empty());
        assert!(!f.files.contains_key("/data/talk.json"));
    }
}
