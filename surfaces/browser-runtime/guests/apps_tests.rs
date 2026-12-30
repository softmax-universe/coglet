//! A question for another app, from the asking face to that app's page and back.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[cfg(feature = "cogent")]
const APP: &str = "/user/a/runtimes/w1";
#[cfg(feature = "cogent")]
const ASKER: &str = "/user/a/session";

#[derive(Default)]
struct Fake {
    files: BTreeMap<String, Vec<u8>>,
    asked: Vec<Action>,
    #[cfg(feature = "cogent")]
    rows: u64,
    steps: u64,
}

impl Host for Fake {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        if let Operation::Emit = operation {
            self.asked.push(Action::from_cbor(bytes).unwrap());
        }
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).map(|bytes| {
            let from = bytes.len().min(offset as usize);
            bytes[from..bytes.len().min(from + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}

impl Fake {
    fn new() -> Self {
        let manifest = json!({"id": format!("coglet:{}", "1".repeat(64)),
            "required_capabilities": ["chat.complete", "router.send"]});
        let mut fake = Self::default();
        let manifest = serde_json::to_vec(&manifest).unwrap();
        fake.files.insert("/code/manifest.json".into(), manifest);
        fake
    }
    fn step(&mut self, kind: &str, payload: Value) -> Vec<(String, Value)> {
        let event: Event = serde_json::from_value(json!({
            "source": format!("coglet:{}", "1".repeat(64)), "kind": kind, "seq": 1,
            "logical_time": 1, "payload": payload, "correlation_id": "2".repeat(32)}))
        .unwrap();
        self.steps += 1;
        let step = self.steps;
        #[cfg(feature = "cogent")]
        let wake = crate::cogent::wake::<Fake>;
        #[cfg(feature = "babybear")]
        let wake = crate::babybear::wake::<Fake>;
        wake(&mut Context::new(self, step, 1, 7), &[event]).unwrap();
        let sent = |a: Action| (a.id, serde_json::to_value(&a.args).unwrap());
        self.asked.drain(..).map(sent).collect()
    }
    fn hear(&mut self, from: &str, kind: &str, body: Value) -> Vec<(String, Value)> {
        let payload = json!({"sender_path": from, "kind": kind, "payload_json": body.to_string()});
        self.step("router.message", payload)
    }
    #[cfg(feature = "cogent")]
    fn refuse(&mut self, id: &str) -> Vec<(String, Value)> {
        let (index, row) = (self.rows, format!("row{}", self.rows));
        self.rows += 1;
        let outcome = json!({"id": id, "status": "failed",
            "error": {"code": "permission_denied"}});
        let line = json!({"event": {"payload": outcome}, "id": row, "index": index});
        let inbox = self.files.entry("/data/inbox.jsonl".into()).or_default();
        inbox.extend(format!("{line}\n").bytes());
        self.step("runtime.inbox", json!({"index": index, "id": row}))
    }
}

#[cfg(feature = "cogent")]
fn said(sent: &[(String, Value)]) -> (String, Value) {
    assert_eq!(sent.len(), 1);
    let args = &sent[0].1;
    let body = serde_json::from_str(args["payload_json"].as_str().unwrap()).unwrap();
    (args["target_path"].as_str().unwrap().to_owned(), body)
}

#[cfg(feature = "cogent")]
fn ask(fake: &mut Fake, app_ask: Value) -> Vec<(String, Value)> {
    fake.hear(
        ASKER,
        "cogent.ask",
        json!({"app_ask": app_ask, "number": 7}),
    )
}

#[cfg(feature = "cogent")]
#[test]
fn a_question_goes_to_the_app_and_only_its_answer_comes_back_once() {
    let mut fake = Fake::new();
    let (to, body) = said(&ask(
        &mut fake,
        json!({"path": APP, "text": "What is open?"}),
    ));
    assert_eq!(to, format!("{APP}/babybear"));
    let id = body["app_ask"]["id"].clone();
    assert_eq!(body["app_ask"]["text"], "What is open?");

    let answer = json!({"app_answer": {"id": id, "say": "A list."}});
    for from in [
        "/user/a/runtimes/w2/babybear",
        "/user/b/runtimes/w1/babybear",
        APP,
    ] {
        assert!(
            fake.hear(from, "app.answer", answer.clone()).is_empty(),
            "{from}"
        );
    }
    let other = json!({"app_answer": {"id": 99, "say": "Stale."}});
    assert!(fake.hear(&to, "app.answer", other).is_empty());

    let (to_face, body) = said(&fake.hear(&to, "app.answer", answer.clone()));
    assert_eq!(
        (to_face.as_str(), &body),
        (ASKER, &json!({"say": "A list.", "number": 7}))
    );
    assert!(fake.hear(&to, "app.answer", answer).is_empty(), "only once");
}

#[cfg(feature = "cogent")]
#[test]
fn a_probe_and_a_refusal_are_told_to_the_asker() {
    let mut fake = Fake::new();
    let sent = ask(&mut fake, json!({"path": APP}));
    let (to, body) = said(&sent);
    assert!(body["app_ask"]["text"].is_null());
    let answer = json!({"app_answer": {"id": body["app_ask"]["id"]}});
    let (_, body) = said(&fake.hear(&to, "app.answer", answer));
    assert_eq!(body, json!({"app": "ready", "number": 7}));

    let sent = ask(&mut fake, json!({"path": APP, "text": "Hi"}));
    let (to_face, body) = said(&fake.refuse(&sent[0].0));
    assert_eq!(to_face, ASKER);
    assert!(body["trouble"].is_string());
}

#[cfg(feature = "cogent")]
#[test]
fn only_a_runtime_of_a_person_is_asked_and_only_by_their_faces() {
    let mut fake = Fake::new();
    for path in [
        "/user/a/cogent",
        "/user/a/runtimes/..",
        "/sys/a/runtimes/w",
        "",
    ] {
        let (to, body) = said(&ask(&mut fake, json!({"path": path, "text": "Hi"})));
        assert_eq!(to, ASKER, "{path}");
        assert!(body["trouble"].is_string());
    }
    let body = json!({"app_ask": {"path": APP, "text": "Hi"}, "number": 1});
    assert!(fake.hear(ASKER, "vulcan.ask", body).is_empty());
}

#[cfg(feature = "babybear")]
#[test]
fn the_face_hands_the_question_to_its_page_and_answers_the_asker_once() {
    let mut fake = Fake::new();
    let question = json!({"app_ask": {"id": 3, "text": "Hi", "voice": true}});
    let sent = fake.hear("/user/a/cogent", "app.ask", question);
    let shown: Value = serde_json::from_str(sent[0].1["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        shown,
        json!({"app_ask": {"id": 3, "from": "/user/a/cogent", "text": "Hi", "voice": true}})
    );

    let submit = |fake: &mut Fake, text: Value| {
        let payload = json!({"target": "babybear", "text": text.to_string()});
        fake.step("page.submit", payload)
    };
    assert!(submit(&mut fake, json!({"app_answer": {"id": 4, "say": "no"}})).is_empty());
    let answer = json!({"app_answer": {"id": 3, "say": "Hello."}});
    let sent = submit(&mut fake, answer.clone());
    assert_eq!(sent[0].1["target_path"], "/user/a/cogent");
    assert_eq!(sent[0].1["kind"], "app.answer");
    assert!(submit(&mut fake, answer).is_empty());
}
