use super::*;

pub(super) fn valid_kind(kind: &str) -> bool {
    let parts: Vec<_> = kind.split('.').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            (1..=32).contains(&part.len())
                && part.as_bytes()[0].is_ascii_lowercase()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
}
impl Fake {
    fn settled(&mut self, outcome: Value) {
        self.with_manifest();
        let row = json!({"event":{"payload":outcome}});
        self.files
            .entry("/data/inbox.jsonl".into())
            .or_default()
            .extend(format!("{row}\n").bytes());
        let mut e = event();
        e.kind = "runtime.inbox".into();
        self.run(|ctx| crate::cogent::wake(ctx, &[e]).unwrap());
    }
    fn fail_send(&mut self, id: &str) {
        self.settled(json!({"id":id,"status":"failed","error":{"code":"unavailable"}}));
    }
}
#[test]
fn fake_refuses_real_host_invalid_kinds() {
    for kind in [
        "store",
        "Store.ask",
        "store.Ask",
        "store.ask.more",
        ".ask",
        "store.",
        "store.a-b",
        "1store.ask",
        "store.é",
        &format!("store.{}", "a".repeat(33)),
    ] {
        let mut f = Fake::setup();
        f.run(|ctx| {
            act(
                ctx,
                &manifest(),
                "router.send",
                json!({"kind":kind}),
                &event(),
            )
            .unwrap()
        });
        assert!(f.actions.is_empty(), "{kind}");
        assert_eq!(f.rejected[0]["error"]["code"], "invalid_argument");
    }
    for kind in [
        "store.ask",
        "helper.ask",
        "a.b_12",
        &format!("{}.{}", "a".repeat(32), "b".repeat(32)),
    ] {
        assert!(valid_kind(kind));
    }
}
#[test]
fn failed_lookup_closes_immediately_and_late_reply_cannot_dispatch() {
    let mut f = Fake::setup();
    f.start(form(&["birthday"]));
    assert!(f.rejected.is_empty());
    let send = f.actions[0].id.clone();
    let args = serde_json::to_value(&f.actions[0].args).unwrap();
    assert_eq!(args["kind"], "store.ask");
    let query = f.messages().remove(0).1;
    f.fail_send(&send);
    let replies = f.messages();
    assert_eq!(replies.len(), 1);
    Fake::says(&replies[0].1, "unavailable");
    assert_eq!(replies[0].1["form_details_waiting"], false);
    f.closed();
    f.fail_send(&send);
    f.store(json!({"id":query["id"],"values":{"birthday":"1990-02-03"}}));
    f.expire_at(STORE_WAIT + 1);
    assert!(f.messages().is_empty());
}
#[test]
fn failure_of_one_send_keeps_other_store_and_all_failed_is_unavailable() {
    for all_failed in [false, true] {
        let (mut f, qs) = multi_tests::attached(&["birthday"]);
        let state: State = serde_json::from_slice(&f.files[STATE]).unwrap();
        let sends: Vec<_> = [multi_tests::A, multi_tests::B]
            .iter()
            .map(|path| {
                state.pending[0]
                    .queries
                    .iter()
                    .find(|q| q.path == *path)
                    .unwrap()
                    .send
                    .clone()
            })
            .collect();
        f.fail_send(&sends[0]);
        assert!(f.messages().is_empty());
        if all_failed {
            f.fail_send(&sends[1]);
            Fake::says(&f.messages()[0].1, "unavailable");
            f.closed();
        } else {
            f.hear(
                multi_tests::B,
                "store.result",
                json!({"id":qs[1]["id"],"values":{"birthday":"1990-02-03"}}),
            );
            has_values(&f.task(), json!({"birthday":"1990-02-03"}));
        }
    }
}
#[test]
fn failed_save_reports_without_waiting() {
    let mut f = Fake::waiting(&["birthday"]);
    f.owner(json!({"number":2,"ask":{"text":owner_values(true)}}));
    let send = f.actions[0].id.clone();
    let args = serde_json::to_value(&f.actions[0].args).unwrap();
    assert_eq!(args["kind"], "store.ask");
    f.messages();
    f.fail_send(&send);
    Fake::says(&f.messages()[0].1, "did not confirm saving");
    f.closed();
}
