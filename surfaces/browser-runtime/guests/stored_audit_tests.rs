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
