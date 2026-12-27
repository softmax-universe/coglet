//! A tab that has been open for long has a long inbox. A step may move only so many bytes,
//! and a coglet whose step fails is gone, with what it kept.
use coglet_guest_rust::{Action, Context, Event, Host, HostError, Operation};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The `host_bytes` of a step in `dev/store.mjs`.
const BUDGET: usize = 1 << 20;
const INBOX: &str = "/data/inbox.jsonl";

type Wake = fn(&mut Context<'_, Tab>, &[Event]) -> Result<(), HostError>;

#[derive(Default)]
struct Tab {
    files: BTreeMap<String, Vec<u8>>,
    /// What the step read, and what it asked for.
    read: usize,
    asked: Vec<Action>,
    rows: u64,
    steps: u64,
}

impl Tab {
    fn take(&mut self, bytes: &[u8]) -> Result<Option<Vec<u8>>, HostError> {
        self.read += bytes.len();
        if self.read > BUDGET {
            return Err(HostError::ResourceExhausted);
        }
        Ok(Some(bytes.to_vec()))
    }
}

impl Host for Tab {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        if let Operation::Emit = operation {
            self.asked.push(Action::from_cbor(bytes).unwrap());
        }
        0
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        match self.files.get(path).cloned() {
            Some(bytes) => self.take(&bytes),
            None => Ok(None),
        }
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        let Some(bytes) = self.files.get(path) else {
            return Ok(None);
        };
        let from = bytes.len().min(offset as usize);
        let part = bytes[from..bytes.len().min(from + limit)].to_vec();
        self.take(&part)
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}

impl Tab {
    fn new() -> Self {
        let manifest = json!({"id": format!("coglet:{}", "1".repeat(64)),
            "required_capabilities": ["page.render"]});
        let mut tab = Self::default();
        let manifest = serde_json::to_vec(&manifest).unwrap();
        tab.files.insert("/code/manifest.json".into(), manifest);
        tab
    }

    /// Adds an outcome to the inbox. Returns the wake that says so.
    fn outcome(&mut self, payload: Value) -> (&'static str, Value) {
        let (index, id) = (self.rows, format!("row{}", self.rows));
        self.rows += 1;
        let row = json!({"event": {"payload": payload}, "id": id, "index": index});
        let inbox = self.files.entry(INBOX.into()).or_default();
        inbox.extend(format!("{row}\n").bytes());
        ("runtime.inbox", json!({"index": index, "id": id}))
    }

    /// One step. Returns what it asked for.
    fn step(&mut self, wake: Wake, events: &[(&str, Value)]) -> Vec<(String, Value)> {
        let event = |(kind, payload): &(&str, Value)| -> Event {
            serde_json::from_value(json!({"source": format!("coglet:{}", "1".repeat(64)),
                "kind": kind, "seq": 1, "logical_time": 1, "payload": payload,
                "correlation_id": "2".repeat(32)}))
            .unwrap()
        };
        let events: Vec<_> = events.iter().map(event).collect();
        (self.read, self.steps) = (0, self.steps + 1);
        let step = self.steps;
        wake(&mut Context::new(self, step, 1, 7), &events).unwrap();
        let asked = |a: Action| (a.id, serde_json::to_value(&a.args).unwrap());
        self.asked.drain(..).map(asked).collect()
    }

    /// Rows of more than the budget in all, that nothing waits for.
    fn has_been_open_for_long(&mut self, wake: Wake) {
        for n in 0..100 {
            let done = json!({"id": format!("{n:032}"), "status": "succeeded",
                "result": "x".repeat(16_000)});
            let done = self.outcome(done);
            assert!(self.step(wake, &[done]).is_empty());
            assert!(self.read < 128 * 1024, "row {n}: {}", self.read);
        }
        assert!(self.files[INBOX].len() > BUDGET);
    }
}

#[cfg(feature = "babybear")]
#[test]
fn babybear_answers_however_long_its_inbox_is() {
    let mut tab = Tab::new();
    let wake: Wake = crate::babybear::wake::<Tab>;
    // From empty, as its own exchanges make it, and then as it is after many more.
    for n in 0..100 {
        if n == 3 {
            tab.has_been_open_for_long(wake);
        }
        let text = json!({"text": format!("question {n}")}).to_string();
        let submit = ("page.submit", json!({"target": "babybear", "text": text}));
        let asked = tab.step(wake, &[submit]);
        let (question, _) = &asked[0];
        let answer = json!({"text": format!("answer {n} {}", "y".repeat(12_000))}).to_string();
        // The drawing's outcome and the model's, both in one step.
        let wakes = [
            tab.outcome(json!({"id": asked[1].0, "status": "succeeded"})),
            tab.outcome(json!({"id": question, "status": "succeeded",
                "result": {"payload_json": answer}})),
        ];
        let shown = tab.step(wake, &wakes);
        assert_eq!(shown.len(), 1);
        let text = shown[0].1["text"].as_str().unwrap();
        assert!(text.contains(&format!("answer {n} ")), "{text}");
        assert!(tab.read < 128 * 1024, "question {n}: {}", tab.read);
    }
}

#[cfg(feature = "chat")]
#[test]
fn page_chat_hears_of_a_lost_line_however_long_its_inbox_is() {
    let wake: Wake = crate::chat::wake::<Tab>;
    let mut tab = Tab::new();
    tab.has_been_open_for_long(wake);
    for n in 0..2 {
        let submit = ("page.submit", json!({"text": "/user/a/b hello"}));
        let sent = tab.step(wake, &[submit]);
        let lost = tab.outcome(json!({"id": sent[0].0, "status": "failed",
            "error": {"code": "not_found"}}));
        // Two wakes in one step say it once.
        let other = tab.outcome(json!({"id": "drawn", "status": "succeeded"}));
        let shown = tab.step(wake, &[lost, other]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1["text"], "not delivered: not_found");
        assert!(tab.read < 40 * 1024, "line {n}: {}", tab.read);
    }
}
