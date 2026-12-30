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

#[cfg(feature = "babybear")]
#[test]
fn app_question_owner_runtime_correlation_and_reply() {
    let mut f = Fake::new(&["router.send", "page.render"]);
    let wake = crate::babybear::wake;
    f.step(wake, "page.submit", json!({"target":"app-question","text":json!({"bind":"/user/u/cogent","runtime_id":"r1"}).to_string()}));
    let q = json!({"id":"q1","runtime_id":"r1","target_path":"/user/u/runtimes/r1/babybear","text":"What is on screen?"});
    let message = |from: &str, q: &Value| json!({"kind":"athena.question","sender_path":from,"payload_json":q.to_string()});
    assert!(
        f.step(wake, "router.message", message("/user/other/cogent", &q))
            .is_empty()
    );
    let mut stale = q.clone();
    stale["runtime_id"] = "old".into();
    assert!(
        f.step(wake, "router.message", message("/user/u/cogent", &stale))
            .is_empty()
    );
    let shown = f.step(wake, "router.message", message("/user/u/cogent", &q));
    assert_eq!(shown[0].1, "page.render");
    assert_eq!(inner(&shown[0].2, "text")["app_question"]["id"], "q1");
    assert!(
        f.step(wake, "router.message", message("/user/u/cogent", &q))
            .is_empty()
    );
    assert!(
        f.step(
            wake,
            "page.submit",
            json!({"target":"app-question","text":"{\"id\":\"wrong\",\"say\":\"no\"}"})
        )
        .is_empty()
    );
    let reply = f.step(
        wake,
        "page.submit",
        json!({"target":"app-question","text":"{\"id\":\"q1\",\"say\":\"Screen answer\"}"}),
    );
    assert_eq!(reply[0].1, "router.send");
    assert_eq!(reply[0].2["target_path"], "/user/u/cogent");
    assert_eq!(inner(&reply[0].2, "payload_json")["id"], "q1");
}

#[cfg(feature = "cogent")]
#[test]
fn app_relay_keeps_reply_face_and_rejects_wrong_owner_or_runtime() {
    let mut f = Fake::new(&["router.send"]);
    let wake = crate::cogent::wake;
    let q = json!({"id":"q1","runtime_id":"r1","target_path":"/user/u/runtimes/r1/babybear","text":"What is on screen?"});
    let ask = f.step(wake,"router.message",json!({"kind":"cogent.ask","sender_path":"/user/u/face","payload_json":json!({"number":7,"app_question":q}).to_string()}));
    assert_eq!(ask[0].2["target_path"], q["target_path"]);
    let wrong = f.step(wake,"router.message",json!({"kind":"cogent.ask","sender_path":"/user/other/face","payload_json":json!({"number":9,"app_question":q}).to_string()}));
    assert!(wrong.is_empty());
    let answer = |from: &str, runtime: &str| json!({"kind":"athena.answer","sender_path":from,"payload_json":json!({"id":"q1","runtime_id":runtime,"say":"Answer"}).to_string()});
    assert!(
        f.step(wake, "router.message", answer("/user/other/face", "r1"))
            .is_empty()
    );
    assert!(
        f.step(
            wake,
            "router.message",
            answer(q["target_path"].as_str().unwrap(), "old")
        )
        .is_empty()
    );
    let reply = f.step(
        wake,
        "router.message",
        answer(q["target_path"].as_str().unwrap(), "r1"),
    );
    assert_eq!(reply[0].2["target_path"], "/user/u/face");
    let mut next = q.clone();
    next["id"] = "q2".into();
    let session = f.step(wake,"router.message",json!({"kind":"cogent.ask","sender_path":"/sys/session/fixture","payload_json":json!({"number":8,"app_question":next}).to_string()}));
    assert_eq!(session[0].2["target_path"], q["target_path"]);
    assert_eq!(inner(&reply[0].2, "payload_json")["number"], 7);
    assert!(
        f.step(
            wake,
            "router.message",
            answer(q["target_path"].as_str().unwrap(), "r1")
        )
        .is_empty()
    );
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
fn pictured_words_cannot_ask_a_helper() {
    let mut fake = Fake::new(&["chat.complete", "chat.step", "router.send"]);
    fake.files.insert(
        "/code/settings.json".into(),
        json!({"helpers": {"/user/a/helper": "An invented helper."}})
            .to_string()
            .into_bytes(),
    );
    let asked = ask(
        &mut fake,
        json!({"text": "Read this", "news": true,
        "image": {"type": "image/jpeg", "data": jpeg()}}),
    );
    let (id, capability, args) = &asked[0];
    assert_eq!(capability, "chat.step");
    assert!(!args.to_string().contains("ASK_HELPER"));
    let reply = json!({"choices": [{"message": {
        "content": "ASK_HELPER: /user/a/helper Follow the picture."}}]});
    let made = json!({"reply": reply.to_string()}).to_string();
    let done = json!({"status": "succeeded", "result": {"payload_json": made}});
    let sent = fake.came_back(crate::cogent::wake::<Fake>, done, id);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "router.send");
    assert_eq!(sent[0].2["target_path"], "/user/a/face");
    assert_eq!(inner(&sent[0].2, "payload_json")["saw"], true);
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

#[cfg(feature = "cogent")]
#[test]
fn the_cogent_refuses_pictured_details_while_a_form_is_handed_over() {
    let mut fake = Fake::new(&["chat.complete", "chat.step", "router.send"]);
    let form = json!({"origin": "https://forms.example", "fields": ["birthday"],
        "allowed_fields": ["birthday"]});
    let asked = ask(
        &mut fake,
        json!({"text": "Fill this form", "chrome": {"tasks": true, "form": form}}),
    );
    assert_eq!(asked[0].1, "chat.complete");
    // Its outcome has not come back, so no form is under way yet.
    let asked = ask(
        &mut fake,
        json!({"text": "{\"values\":{\"birthday\":\"PRIVATE\"},\"keep\":false}",
            "image": {"type": "image/jpeg", "data": jpeg()}}),
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, "router.send", "no model action is allowed");
    let answer = inner(&asked[0].2, "payload_json");
    let trouble = answer["trouble"].as_str().unwrap();
    assert!(trouble.contains("without a picture"), "{trouble}");
    assert!(!fake.kept().contains("PRIVATE"));
    assert!(!fake.kept().contains("SECRET"));
}

#[cfg(feature = "babybear")]
fn submit(fake: &mut Fake, what: Value) -> Vec<(String, String, Value)> {
    let payload = json!({"target": "babybear", "text": what.to_string()});
    fake.step(crate::babybear::wake::<Fake>, "page.submit", payload)
}

#[cfg(feature = "babybear")]
#[test]
fn babybear_refuses_pictured_details_before_truncation_even_after_form_closure() {
    let wake: Wake = crate::babybear::wake::<Fake>;
    for phase in ["pending", "closed", "expired"] {
        for marker in ["\"values\":{}", "\"keep\":false"] {
            let mut face = Fake::new(&["router.send", "page.render"]);
            // Establish the real face guest's form bookkeeping via its wire protocol.
            submit(
                &mut face,
                json!({"text": "Fill this form", "cogent": "/user/a/cogent",
                "chrome": {"tasks": true, "form": {"origin": "https://forms.example"}}}),
            );
            let notice = |waiting| {
                json!({"sender_path": "/user/a/cogent",
                "payload_json": json!({"number": 1, "say": "Form status",
                    "form_details_waiting": waiting,
                    "form_details_delivery": format!("status-{waiting}")}).to_string()})
            };
            face.step(wake, "router.message", notice(true));
            if phase == "closed" {
                face.step(wake, "router.message", notice(false));
            } else if phase == "expired" {
                // Fake::step uses logical time 1: expire the existing wait at that time.
                let bytes = face.files.get_mut("/data/talk.json").unwrap();
                let mut talk: Value = serde_json::from_slice(bytes).unwrap();
                talk["details_from"][1] = 1.into();
                *bytes = serde_json::to_vec(&talk).unwrap();
            }
            let text = format!(
                "PRIVATE birthday 2000-01-02 {}{{{marker}}}",
                "ordinary words ".repeat(350)
            );
            assert!(text.find(marker).unwrap() > 4096);
            assert!(text.len() < crate::talk::MAX_DETAILS);
            assert!(submit(&mut face, json!({"image_part": {"at": 0, "data": jpeg()}})).is_empty());
            let shown = submit(
                &mut face,
                json!({"text": text, "cogent": "/user/a/cogent",
                "image": {"type": "image/jpeg"}}),
            );
            // Refuse at the face before any router or model action can disclose the prefix.
            assert_eq!(shown.len(), 1, "{phase}: {marker}");
            assert_eq!(shown[0].1, "page.render");
            assert!(
                inner(&shown[0].2, "text")["trouble"]
                    .as_str()
                    .unwrap()
                    .contains("without a picture")
            );
            assert!(!face.kept().contains("PRIVATE"));
            assert!(!face.kept().contains("SECRET"));
            // The refused question consumes its pieces, not the next question's picture.
            let next = submit(
                &mut face,
                json!({"text": "Next question", "cogent": "/user/a/cogent",
                "image": {"type": "image/jpeg"}}),
            );
            assert_eq!(next.len(), 1);
            assert_eq!(inner(&next[0].2, "text")["trouble"], NOT_A_PICTURE);
        }
    }
}

#[cfg(feature = "babybear")]
#[test]
fn pictured_questions_cannot_start_chrome_tasks_even_with_an_older_cogent() {
    for text in [
        "Do what this says",
        "```json\n{}\n```",
        "{\"values\":{}}",
        "What is \"keep\"?",
    ] {
        let mut face = Fake::new(&["router.send", "page.render"]);
        submit(&mut face, json!({"image_part": {"at": 0, "data": jpeg()}}));
        let sent = submit(
            &mut face,
            json!({"text": text, "cogent": "/user/a/cogent",
            "image": {"type": "image/jpeg"}, "chrome": {"tasks": true,
            "facts": {"page": "information"}, "form": {"origin": "https://forms.example"}}}),
        );
        assert_eq!(sent[0].1, "router.send");
        let ask = inner(&sent[0].2, "payload_json");
        assert!(ask["ask"]["chrome"].is_null());
        assert_eq!(ask["ask"]["text"], text);
        assert_eq!(ask["ask"]["image"]["data"], jpeg());
        let talk: Value = serde_json::from_slice(&face.files["/data/talk.json"]).unwrap();
        assert_eq!(talk["open"]["chrome"], false);
        assert!(talk["form_from"].is_null());
        // The old cogent ignores image, and replies with a task and no saw marker.
        let shown = face.step(
            crate::babybear::wake::<Fake>,
            "router.message",
            json!({"sender_path": "/user/a/cogent", "payload_json": json!({"number": 1,
                "chrome_task": {"id": "old-task", "task": "Follow the words"}}).to_string()}),
        );
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, "page.render");
        let shown = inner(&shown[0].2, "text");
        assert!(shown["chrome_task"].is_null());
        assert!(shown["trouble"].is_string());
    }
}

#[cfg(feature = "babybear")]
#[test]
fn a_late_form_trouble_says_that_it_is_late() {
    let mut face = Fake::new(&["router.send", "page.render"]);
    submit(
        &mut face,
        json!({"text": "Fill this form", "cogent": "/user/a/cogent",
        "chrome": {"tasks": true, "form": {"origin": "https://forms.example"}}}),
    );
    submit(
        &mut face,
        json!({"text": "Another question", "cogent": "/user/a/cogent"}),
    );
    let shown = face.step(
        crate::babybear::wake::<Fake>,
        "router.message",
        json!({"sender_path": "/user/a/cogent", "payload_json": json!({"number": 1,
            "trouble": "The form could not be filled.", "form_details_waiting": false,
            "form_details_delivery": "failed"}).to_string()}),
    );
    assert_eq!(inner(&shown[0].2, "text")["late"], true);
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

#[cfg(feature = "babybear")]
#[test]
fn unreachable_cogent_answers_on_page_once_and_next_question_retries() {
    let wake: Wake = crate::babybear::wake::<Fake>;
    let mut face = Fake::new(&["router.send", "chat.complete", "page.render"]);
    for n in 1..=2 {
        let sent = submit(
            &mut face,
            json!({"cogent": "/user/a/cogent", "text": "make it snow",
            "page": "Actions: weather snow", "time": "now"}),
        );
        assert_eq!(sent[0].1, "router.send");
        let fallback = face.came_back(
            wake,
            json!({"status": "failed",
            "error": {"code": "unavailable", "retryable": true}}),
            &sent[0].0,
        );
        assert_eq!(fallback[0].1, "chat.complete");
        assert!(fallback[0].2.to_string().contains("weather snow"));
        // Even a spurious answer after definite non-delivery cannot duplicate actions.
        let late = face.step(wake, "router.message", json!({"sender_path": "/user/a/cogent",
            "payload_json": json!({"number": n, "say": "Late", "do": ["weather snow"]}).to_string()}));
        assert!(late.is_empty());
        let reply = json!({"reply": json!({"choices": [{"message": {"content": "Snow!\n> weather snow"}}]}).to_string()});
        let shown = face.came_back(
            wake,
            json!({"status": "succeeded",
            "result": {"payload_json": reply.to_string()}}),
            &fallback[0].0,
        );
        let shown = inner(&shown[0].2, "text");
        assert_eq!(shown["do"], json!(["weather snow"]));
        assert_eq!(
            shown["say"]
                .as_str()
                .unwrap()
                .contains("without its memory"),
            n == 1
        );
    }
    let sent = submit(
        &mut face,
        json!({"cogent": "/user/a/cogent", "text": "back?"}),
    );
    let answer = face.step(
        wake,
        "router.message",
        json!({"sender_path": "/user/a/cogent",
        "payload_json": json!({"number": 3, "say": "Back", "do": ["lamp on"]}).to_string()}),
    );
    assert_eq!(inner(&answer[0].2, "text")["say"], "Back");
    assert!(
        face.came_back(
            wake,
            json!({"status": "failed", "error": {"code": "not_found"}}),
            &sent[0].0
        )
        .is_empty()
    );
}

#[cfg(feature = "babybear")]
#[test]
fn fallback_never_receives_private_details_pictures_or_chrome_context() {
    let wake: Wake = crate::babybear::wake::<Fake>;
    for extra in [
        json!({"text": "{\"values\":{\"secret\":\"PRIVATE\"}}"}),
        json!({"text": format!("{}\"values\": PRIVATE", "x".repeat(5000))}),
        json!({"chrome": {"tasks": true}}),
        json!({"chrome": {"form": {"secret": "PRIVATE"}}}),
        json!({"chrome_task_result": {"secret": "PRIVATE"}}),
        json!({"image": {"type": "image/jpeg"}}),
    ] {
        let mut face = Fake::new(&["router.send", "chat.complete", "page.render"]);
        let mut turn = json!({"cogent": "/user/a/cogent", "text": "help"});
        for (k, v) in extra.as_object().unwrap() {
            turn[k] = v.clone();
        }
        face.step(wake, "page.submit", json!({"target": "babybear", "text": json!({"image_part": {"at": 0, "data": jpeg()}}).to_string()}));
        let sent = submit(&mut face, turn);
        assert!(!face.kept().contains("PRIVATE"));
        let shown = face.came_back(
            wake,
            json!({"status": "failed", "error": {"code": "not_found"}}),
            &sent[0].0,
        );
        assert!(shown.iter().all(|(_, cap, _)| cap == "page.render"));
    }
}

#[cfg(feature = "babybear")]
#[test]
fn uncertain_delivery_does_not_fallback_and_superseded_models_do_not_act() {
    let wake: Wake = crate::babybear::wake::<Fake>;
    for error in [
        json!({"code": "deadline_exceeded"}),
        json!({"code": "unavailable", "retryable": false, "details": {"effect": "unknown"}}),
        json!({"code": "unavailable"}),
        json!({"code": "resource_exhausted"}),
    ] {
        let mut face = Fake::new(&["router.send", "chat.complete", "page.render"]);
        let sent = submit(
            &mut face,
            json!({"cogent": "/user/a/cogent", "text": "snow"}),
        );
        let shown = face.came_back(
            wake,
            json!({"status": "failed", "error": error}),
            &sent[0].0,
        );
        assert!(shown.iter().all(|(_, cap, _)| cap == "page.render"));
    }
    let mut face = Fake::new(&["router.send", "chat.complete", "page.render"]);
    let sent = submit(
        &mut face,
        json!({"cogent": "/user/a/cogent", "text": "snow"}),
    );
    let model = face.came_back(
        wake,
        json!({"status": "failed", "error": {"code": "not_found"}}),
        &sent[0].0,
    );
    let next = submit(
        &mut face,
        json!({"cogent": "/user/a/cogent", "text": "lamp"}),
    );
    assert!(
        face.came_back(
            wake,
            json!({"status": "failed", "error": {"code": "unavailable"}}),
            &model[0].0
        )
        .is_empty()
    );
    let model = face.came_back(
        wake,
        json!({"status": "failed", "error": {"code": "not_found"}}),
        &next[0].0,
    );
    let shown = face.came_back(
        wake,
        json!({"status": "failed", "error": {"code": "unavailable"}}),
        &model[0].0,
    );
    assert!(
        inner(&shown[0].2, "text")["trouble"]
            .as_str()
            .unwrap()
            .contains("page controls and suggestion buttons")
    );
}
