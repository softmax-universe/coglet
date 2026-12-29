//! Pictures, from a face to the model and back, with a made-up host.
use crate::talk::{MAX_IMAGE, NOT_A_PICTURE};
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Wake = fn(&mut Context<'_, Fake>, &[Event]) -> Result<(), HostError>;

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
    fn new(capabilities: &[&str]) -> Self {
        let manifest = json!({"id": format!("coglet:{}", "1".repeat(64)),
            "required_capabilities": capabilities});
        let mut fake = Self::default();
        let manifest = serde_json::to_vec(&manifest).unwrap();
        fake.files.insert("/code/manifest.json".into(), manifest);
        fake
    }

    /// One step. Returns the capability and arguments of what it asked for.
    fn step(&mut self, wake: Wake, kind: &str, payload: Value) -> Vec<(String, String, Value)> {
        let event: Event = serde_json::from_value(json!({
            "source": format!("coglet:{}", "1".repeat(64)), "kind": kind, "seq": 1,
            "logical_time": 1, "payload": payload, "correlation_id": "2".repeat(32)}))
        .unwrap();
        self.steps += 1;
        let step = self.steps;
        wake(&mut Context::new(self, step, 1, 7), &[event]).unwrap();
        let asked = |a: Action| {
            let args = serde_json::to_value(&a.args).unwrap();
            (a.id, a.capability, args)
        };
        self.asked.drain(..).map(asked).collect()
    }

    /// The outcome of the action `id`.
    #[cfg(feature = "cogent")]
    fn came_back(
        &mut self,
        wake: Wake,
        mut outcome: Value,
        id: &str,
    ) -> Vec<(String, String, Value)> {
        outcome["id"] = id.into();
        let (index, row) = (self.rows, format!("row{}", self.rows));
        self.rows += 1;
        let line = json!({"event": {"payload": outcome}, "id": row, "index": index});
        let inbox = self.files.entry("/data/inbox.jsonl".into()).or_default();
        inbox.extend(format!("{line}\n").bytes());
        self.step(wake, "runtime.inbox", json!({"index": index, "id": row}))
    }

    fn kept(&self) -> String {
        let files = self
            .files
            .iter()
            .filter(|(path, _)| *path != "/data/inbox.jsonl");
        files
            .map(|(_, bytes)| String::from_utf8_lossy(bytes))
            .collect()
    }
}

fn inner(args: &Value, name: &str) -> Value {
    serde_json::from_str(args[name].as_str().unwrap()).unwrap()
}

fn jpeg() -> String {
    format!("/9j/{}", "SECRET".repeat(100))
}

#[cfg(feature = "cogent")]
fn ask(fake: &mut Fake, ask: Value) -> Vec<(String, String, Value)> {
    let body = json!({"ask": ask, "number": 1}).to_string();
    let payload =
        json!({"sender_path": "/user/a/face", "kind": "cogent.ask", "payload_json": body});
    fake.step(crate::cogent::wake::<Fake>, "router.message", payload)
}

#[cfg(feature = "cogent")]
#[test]
fn the_cogent_shows_the_model_a_picture_and_keeps_only_a_note() {
    let wake: Wake = crate::cogent::wake::<Fake>;
    let mut fake = Fake::new(&["chat.complete", "chat.step", "router.send"]);
    let image = json!({"type": "image/jpeg", "data": jpeg()});
    let asked = ask(
        &mut fake,
        json!({"text": "", "image": image,
        "chrome": {"tasks": true}}),
    );
    let (id, capability, args) = &asked[0];
    assert_eq!(capability, "chat.step");
    let messages = inner(args, "request")["messages"].clone();
    let content = &messages.as_array().unwrap().last().unwrap()["content"];
    assert_eq!(content[0]["text"], "What is in this picture?");
    let url = format!("data:image/jpeg;base64,{}", jpeg());
    assert_eq!(content[1]["image_url"]["url"], url);
    assert!(
        !messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("CHROME_TASK")
    );
    assert!(!fake.kept().contains("SECRET"));

    let reply = json!({"choices": [{"message": {"content": "CHROME_TASK: no. A cat."}}]});
    let made = json!({"reply": reply.to_string()}).to_string();
    let done = json!({"status": "succeeded", "result": {"payload_json": made}});
    let sent = fake.came_back(wake, done, id);
    let said = inner(&sent[0].2, "payload_json");
    assert_eq!(
        (&said["say"], &said["saw"]),
        (&json!("CHROME_TASK: no. A cat."), &json!(true))
    );
    assert!(
        fake.kept()
            .contains("(I showed you a picture.) What is in this picture?")
    );
    assert!(!fake.kept().contains("SECRET"));

    // What comes next is text, as ever.
    let asked = ask(&mut fake, json!({"text": "```\ncode\n```"}));
    assert_eq!(asked[0].1, "chat.complete");
    assert!(!asked[0].2.to_string().contains("SECRET"));
}

#[cfg(feature = "cogent")]
#[test]
fn the_cogent_says_why_it_did_not_see_a_picture() {
    let wake: Wake = crate::cogent::wake::<Fake>;
    let trouble = |asked: &[(String, String, Value)]| {
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].1, "router.send");
        let said = inner(&asked[0].2, "payload_json");
        assert!(said["saw"].is_null());
        said["trouble"].as_str().unwrap().to_owned()
    };
    let image = json!({"type": "image/jpeg", "data": jpeg()});
    let mut fake = Fake::new(&["chat.complete", "chat.step", "router.send"]);
    for wrong in [
        json!({"type": "image/svg+xml", "data": jpeg()}),
        json!({"type": "image/jpeg", "data": format!("/9j/{}", "A".repeat(MAX_IMAGE))}),
        json!("a picture"),
    ] {
        let asked = ask(&mut fake, json!({"text": "What is it?", "image": wrong}));
        assert_eq!(trouble(&asked), NOT_A_PICTURE);
    }
    // A visitor's cogent has no `chat.step`.
    let mut without = Fake::new(&["chat.complete", "router.send"]);
    let asked = ask(&mut without, json!({"text": "What is it?", "image": image}));
    assert!(trouble(&asked).contains("cannot look at pictures"));
    for (code, why) in [
        ("not_found", "cannot look at pictures"),
        ("invalid", "could not take that picture"),
        ("resource_exhausted", "used up"),
    ] {
        let asked = ask(&mut fake, json!({"text": "What is it?", "image": image}));
        let failed = json!({"status": "failed", "error": {"code": code}});
        let said = trouble(&fake.came_back(wake, failed, &asked[0].0));
        assert!(said.contains(why), "{said}");
    }
}

#[cfg(feature = "cogent")]
#[test]
fn pictured_details_are_recognized_before_truncation_for_pending_and_closed_forms() {
    use crate::form_details::{Form, close_face, start};
    for closed in [false, true] {
        for marker in ["\"values\":{}", "\"keep\":false"] {
            let mut fake = Fake::new(&["chat.complete", "chat.step", "router.send"]);
            fake.files.insert(
                "/code/settings.json".into(),
                br#"{"form_details_store":"/stores/form"}"#.to_vec(),
            );
            let event: Event = serde_json::from_value(json!({
                "source": format!("coglet:{}", "1".repeat(64)), "kind": "router.message",
                "seq": 1, "logical_time": 1, "payload": {}, "correlation_id": "2".repeat(32)
            }))
            .unwrap();
            let form = Form {
                origin: "https://forms.example".into(),
                fields: vec!["birthday".into()],
                allowed_fields: vec!["birthday".into()],
            };
            let mut ctx = Context::new(&mut fake, 1, 1, 7);
            start(
                &mut ctx,
                &json!({"id": format!("coglet:{}", "1".repeat(64))}),
                "/user/a/face",
                json!(1),
                &json!({"id":"task-1", "task":"Fill the form; do not submit."}),
                form,
                &event,
            )
            .unwrap();
            if closed {
                close_face(&mut ctx, "/user/a/face").unwrap();
            }
            fake.asked.clear();
            // Ordinary words survive cut(), but the private-detail marker would not.
            let text = format!("{}{{{marker}}}", "ordinary words ".repeat(350));
            assert!(text.find(marker).unwrap() > 4096);
            let asked = ask(
                &mut fake,
                json!({"text": text,
                "image": {"type": "image/jpeg", "data": jpeg()}}),
            );
            assert_eq!(asked.len(), 1, "closed={closed}, marker={marker}");
            assert_eq!(asked[0].1, "router.send", "no model action is allowed");
            let answer = inner(&asked[0].2, "payload_json");
            assert!(
                answer["trouble"]
                    .as_str()
                    .unwrap()
                    .contains("without a picture")
            );
            assert!(!fake.kept().contains("SECRET"));
        }
    }
}

#[cfg(feature = "babybear")]
fn submit(fake: &mut Fake, what: Value) -> Vec<(String, String, Value)> {
    let payload = json!({"target": "babybear", "text": what.to_string()});
    fake.step(crate::babybear::wake::<Fake>, "page.submit", payload)
}

#[cfg(feature = "babybear")]
#[test]
fn babybear_puts_the_pieces_of_a_picture_to_its_question() {
    let mut fake = Fake::new(&["router.send", "page.render"]);
    let data = jpeg();
    let question = json!({"text": "What is it?", "image": {"type": "image/jpeg"},
        "cogent": "/user/a/cogent"});
    let part = |at: u32, data: &str| json!({"image_part": {"at": at, "data": data}});
    // A second picture replaces the pieces of one that was never asked about.
    assert!(submit(&mut fake, part(0, "/9j/old")).is_empty());
    assert!(submit(&mut fake, part(0, &data[..300])).is_empty());
    assert!(submit(&mut fake, part(1, &data[300..])).is_empty());
    let asked = submit(&mut fake, question.clone());
    let ask = inner(&asked[0].2, "payload_json");
    assert_eq!(
        ask["ask"]["image"],
        json!({"type": "image/jpeg", "data": data})
    );
    assert!(!fake.kept().contains("SECRET"));

    let body = json!({"say": "A cat.", "saw": true, "number": 1}).to_string();
    let answer = json!({"sender_path": "/user/a/cogent", "payload_json": body});
    let shown = fake.step(crate::babybear::wake::<Fake>, "router.message", answer);
    assert_eq!(inner(&shown[0].2, "text")["saw"], true);

    let trouble = |shown: Vec<(String, String, Value)>| {
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, "page.render");
        inner(&shown[0].2, "text")["trouble"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // The pieces went with the question. A lost one, or too many, leave no picture.
    assert_eq!(trouble(submit(&mut fake, question.clone())), NOT_A_PICTURE);
    submit(&mut fake, part(0, &data));
    submit(&mut fake, part(2, "AAAA"));
    assert_eq!(trouble(submit(&mut fake, question.clone())), NOT_A_PICTURE);
    submit(&mut fake, part(0, &data));
    submit(&mut fake, part(1, &"A".repeat(MAX_IMAGE)));
    assert_eq!(trouble(submit(&mut fake, question)), NOT_A_PICTURE);
    // Without a cogent nothing looks at it, and the words don't go to the model alone.
    submit(&mut fake, part(0, &data));
    let alone = json!({"text": "What is it?", "image": {"type": "image/jpeg"}});
    assert!(trouble(submit(&mut fake, alone)).contains("only with my Cogent"));
}
