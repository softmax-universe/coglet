//! Settings exercised through the real guest entry point with a disposable host.
use super::*;

fn put(fake: &mut Fake, path: &str, value: Value) {
    fake.files
        .insert(path.into(), value.to_string().into_bytes());
}

fn rules(fake: &mut Fake) -> String {
    let actions = ask(fake, json!({"text":"Hello"}));
    inner(&actions[0].2, "request")["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn message(fake: &mut Fake, kind: &str, body: Value) -> Vec<(String, String, Value)> {
    fake.step(
        crate::cogent::wake::<Fake>,
        "router.message",
        json!({"sender_path":"/user/a/face", "kind":kind, "payload_json":body.to_string()}),
    )
}

fn outcome(text: &str) -> Value {
    json!({"status":"succeeded", "result":{"payload_json": json!({"text":text}).to_string()}})
}

#[test]
fn settings_are_optional_and_choose_exactly_one_name() {
    let mut fake = Fake::new(&["chat.complete", "router.send"]);
    put(&mut fake, "/data/look.json", json!({"name":"Old Name"}));
    let original = rules(&mut fake);
    assert_eq!(original.matches("That is your name").count(), 1);
    fake.files
        .insert("/data/settings.json".into(), b"{".to_vec());
    assert_eq!(rules(&mut fake), original);
    put(
        &mut fake,
        "/data/settings.json",
        json!({"name":"New Name", "about":"A patient guide",
        "pronouns":"they/them", "voice":"gentle", "personality":"curious",
        "standing_instructions":"Keep answers short"}),
    );
    let changed = rules(&mut fake);
    assert!(!changed.contains("Old Name"));
    assert!(changed.contains("named you New Name"));
    assert_eq!(changed.matches("That is your name").count(), 1);
    for text in [
        "A patient guide",
        "they/them",
        "gentle",
        "curious",
        "Keep answers short",
    ] {
        assert!(changed.contains(text));
    }
    put(&mut fake, "/data/settings.json", json!({"name":" "}));
    assert_eq!(rules(&mut fake), original);
}

#[test]
fn pause_preserves_history_but_settles_answers_and_resumes() {
    let wake: Wake = crate::cogent::wake::<Fake>;
    let mut fake = Fake::new(&["chat.complete", "router.send"]);
    let first = ask(&mut fake, json!({"text":"Remember this"}));
    fake.came_back(wake, outcome("An old answer"), &first[0].0);
    let before = fake.files["/data/talk.json"].clone();
    put(
        &mut fake,
        "/data/settings.json",
        json!({"memory_paused":true}),
    );
    let second = ask(&mut fake, json!({"text":"Do not remember this"}));
    let answer = fake.came_back(wake, outcome("A paused answer"), &second[0].0);
    assert_eq!(
        inner(&answer[0].2, "payload_json")["say"],
        "A paused answer"
    );
    assert_eq!(fake.files["/data/talk.json"], before);
    message(
        &mut fake,
        "cogent.ask",
        json!({"catch_up":{"told":[{
        "id":"from-app", "said":"Paused app words", "answer":"Paused app answer"}]}, "number":2}),
    );
    assert_eq!(fake.files["/data/talk.json"], before);
    put(
        &mut fake,
        "/data/settings.json",
        json!({"memory_paused":false}),
    );
    let third = ask(&mut fake, json!({"text":"Remember again"}));
    fake.came_back(wake, outcome("A new answer"), &third[0].0);
    let saved = String::from_utf8_lossy(&fake.files["/data/talk.json"]);
    assert!(saved.contains("An old answer"));
    assert!(saved.contains("A new answer"));
    assert!(!saved.contains("paused answer"));
}

#[test]
fn pause_blocks_primer_writes_and_pending_tend_notes_not_reads() {
    let wake: Wake = crate::cogent::wake::<Fake>;
    let mut fake = Fake::new(&["chat.complete", "router.send"]);
    let pending = message(
        &mut fake,
        "primer.ask",
        json!({"v":1,"do":"tend","charter":"Care for the book"}),
    );
    put(
        &mut fake,
        "/data/settings.json",
        json!({"memory_paused":true}),
    );
    let before = fake.files.clone();
    for body in [
        json!({"v":1,"do":"remember","events":[]}),
        json!({"v":1,"do":"look","look":{"name":"Changed"}}),
        json!({"v":1,"do":"write","prompt":"Write"}),
        json!({"v":1,"do":"tend","charter":"Tend"}),
        json!({"v":1,"do":"forget","epoch":2}),
    ] {
        let actions = message(&mut fake, "primer.ask", body);
        assert_eq!(
            inner(&actions[0].2, "payload_json")["trouble"],
            "memory_paused"
        );
        assert_eq!(fake.files, before);
    }
    let read = message(&mut fake, "primer.ask", json!({"v":1,"do":"recall"}));
    assert!(inner(&read[0].2, "payload_json")["trouble"].is_null());
    let reply = json!({"choices":[{"message":{"content":"{\"notes\":\"Must not persist\",\"changes\":[],\"did\":\"Nothing\",\"more\":false}"}}]});
    fake.came_back(wake, json!({"status":"succeeded","result":{"payload_json":json!({"reply":reply.to_string()}).to_string()}}), &pending[0].0);
    assert!(!fake.kept().contains("Must not persist"));
}
