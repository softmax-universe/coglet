//! Outbox delivery helper: committed request -> recorded reply -> one immutable
//! ordinary `llm.reply` inbox line. Synthetic data only; no network.
use coglet_llm::{
    Admission, Completion, Gateway, Route,
    delivery::{Delivery, committed_requests},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn router() -> String {
    format!("hub:{}", "1".repeat(64))
}
fn coglet() -> String {
    format!("coglet:{}", "a".repeat(64))
}
fn request(n: u64) -> Value {
    json!({"id":format!("{n:032x}"),"correlation_id":"c".repeat(32),"capability":"llm.complete",
        "model":"small","input":{"prompt":"hello"}})
}
fn open(path: &str) -> Gateway {
    Gateway::open(
        path,
        BTreeMap::from([(
            "small".into(),
            Route {
                provider: "fake".into(),
                ceiling: 10,
            },
        )]),
    )
    .unwrap()
}
fn answer(call: &coglet_llm::Call) -> coglet_llm::Result<Completion> {
    Ok(Completion {
        reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{"text":"hi"}}),
        cost: 7,
    })
}
fn deliver(g: &mut Gateway, c: &str, id: &str, index: u64) -> Delivery {
    g.reply_delivery(c, id, &router(), &"7".repeat(32), 5, 1, index)
        .unwrap()
}

#[test]
fn only_committed_records_hand_requests_to_the_outbox() {
    let req = request(1);
    let committed = json!({"status":"committed","llm_requests":[req]});
    assert_eq!(committed_requests(&committed), vec![req]);
    for record in [
        json!({"status":"aborted","llm_requests":[request(1)]}),
        json!({"status":"committed"}),
        json!({"status":"committed","llm_requests":[]}),
        json!({}),
    ] {
        assert!(committed_requests(&record).is_empty(), "{record}");
    }
}

#[test]
fn delivery_is_the_recorded_runtime_line_and_retry_is_byte_identical() {
    let dir = std::env::temp_dir().join(format!("coglet-llm-delivery-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("gateway.db");
    let path = path.to_str().unwrap();
    let c = coglet();
    let mut g = open(path);
    g.set_budget(&c, 100).unwrap();
    // No terminal reply yet: no inbox line can be fabricated.
    g.enqueue(
        Admission {
            coglet: &c,
            llm_complete_granted: true,
        },
        &request(1),
    )
    .unwrap();
    let id = request(1)["id"].as_str().unwrap().to_owned();
    assert!(
        g.reply_delivery(&c, &id, &router(), &"7".repeat(32), 5, 1, 0)
            .is_err()
    );
    assert!(g.replay_inbox(&c, &id).is_err());
    assert!(g.dispatch_next(answer).unwrap());

    let first = deliver(&mut g, &c, &id, 3);
    let message = &first.message;
    assert!(
        message.get("index").is_none(),
        "runtime allocates the index"
    );
    assert_eq!(message["sender"], router());
    assert_eq!(message["event"]["source"], router());
    assert_eq!(message["event"]["kind"], "llm.reply");
    assert_eq!(message["event"]["correlation_id"], "c".repeat(32));
    assert_eq!(message["event"]["payload"]["request_id"], id);
    // The line is exactly `message + index`, canonical JSON plus newline.
    let mut indexed = message.clone();
    indexed["index"] = json!(3);
    let mut expected = serde_json::to_vec(&indexed).unwrap();
    expected.push(b'\n');
    assert_eq!(first.line, expected);
    assert_eq!(g.replay_inbox(&c, &id).unwrap(), first.line);

    // A retry (even with different counters, or after reopening) is the same bytes and
    // never reaches the provider.
    let again = g
        .reply_delivery(&c, &id, &router(), &"8".repeat(32), 99, 99, 99)
        .unwrap();
    assert_eq!(again, first);
    drop(g);
    let mut g = open(path);
    assert_eq!(
        g.reply_delivery(&c, &id, &router(), &"9".repeat(32), 1, 1, 0)
            .unwrap(),
        first
    );
    assert!(
        !g.dispatch_next(|_| panic!("recovery called a provider"))
            .unwrap()
    );
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}
