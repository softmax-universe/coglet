use super::tests::*;
use super::*;

#[test]
fn moved_member_raises_and_gets_answer_without_replaying_question() {
    let mut lane = Lane::new(json!({}));
    lane.job("job");
    let up = lane.say("a", "/other-root/a", "exception.raised", json!({
        "id":"question", "about":{"job":"0"}, "kind":"permission", "message":"may I?"
    }));
    assert_eq!(kinds(&up), [("/gate", "exception.raised")]);
    let id = up[0].2["id"].as_str().unwrap();
    let out = lane.gate(id, &yes());
    assert_eq!(kinds(&out), [("/other-root/a", "exception.handled")]);
    assert_eq!(out[0].2["id"], "question");
}
