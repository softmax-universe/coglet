use super::*;
use crate::panel::Metric;

#[test]
fn a_copy_does_not_keep_the_id_of_its_original() {
    let (original, copy) = ("coglet:aa", "coglet:bb");
    let digest = Sha256::digest(b"coglet-hosted-surface-v1:coglet:aa");
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let source = format!("surface:{hex}");
    assert_eq!(identity(original, &source).as_deref(), Some(original));
    assert_eq!(identity(copy, &source), None);
    assert_eq!(identity(original, copy).as_deref(), Some(copy));
}

/// Files and staged actions of one coglet, without a runtime.
#[derive(Default)]
struct Fake {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Value>,
    timers: Vec<Value>,
    inbox: u64,
    step: u64,
    now: u64,
}
impl Host for Fake {
    fn call(&mut self, op: coglet_guest_rust::Operation, bytes: &[u8]) -> i32 {
        let value = coglet_types::decode_profile(bytes)
            .unwrap()
            .deserialized()
            .unwrap();
        match op {
            coglet_guest_rust::Operation::Emit => self.actions.push(value),
            coglet_guest_rust::Operation::Timer => self.timers.push(value),
            _ => {}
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
        let rest = self.files[path].get(offset as usize..).unwrap_or(&[]);
        Ok(Some(rest[..rest.len().min(limit)].to_vec()))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.into());
        Ok(())
    }
}
impl Fake {
    fn wake(&mut self, kind: &str, payload: Value) -> Result<(), HostError> {
        let source = format!("coglet:{}", "a".repeat(64));
        let event = json!({"source": source, "kind": kind, "seq": 0, "logical_time": 0,
            "payload": payload, "correlation_id": "0".repeat(32)});
        let event = json_to_cbor(&event).unwrap().deserialized().unwrap();
        self.step += 1;
        let now = self.now;
        run::<Echo, _>(&mut Context::new(self, self.step, now, 0), &[event])
    }
    fn message(&mut self, kind: &str, payload: &str) -> Result<(), HostError> {
        self.wake(
            "router.message",
            json!({"sender_path": "/a", "sender_coglet_id": "", "kind": kind, "payload_json": payload}),
        )
    }
    /// Puts an answer into the inbox without waking the coglet.
    fn row(&mut self, action: &Value, mut payload: Value) {
        payload["id"] = action["id"].clone();
        let row = json!({"index": self.inbox, "id": action["id"],
            "event": {"kind": "action.outcome", "payload": payload}});
        let inbox = self.files.entry(INBOX_PATH.into()).or_default();
        inbox.extend(format!("{row}\n").bytes());
        self.inbox += 1;
    }
    fn answer(&mut self, action: &Value, payload: Value) {
        self.row(action, payload);
        self.wake("runtime.inbox", json!({"index": self.inbox - 1, "id": ""}))
            .unwrap();
    }
    fn sent(&mut self) -> (Vec<Value>, Vec<String>) {
        let actions = std::mem::take(&mut self.actions);
        let bodies = actions
            .iter()
            .map(|a| a["args"]["payload_json"].as_str().unwrap().into());
        (actions.clone(), bodies.collect())
    }
}
/// Sends every message back and keeps the last one.
struct Echo;
impl Coglet for Echo {
    type State = Value;
    fn open(_: &mut ReadCode<'_>) -> Result<Self, HostError> {
        Ok(Self)
    }
    fn handle(&self, state: &mut Value, input: Input, cx: &mut Cx) -> Result<(), HostError> {
        match input {
            Input::Message(m) => {
                cx.send(&m.from, &m.kind, m.body.clone());
                *state = m.body;
            }
            Input::Event { kind, payload } => cx.send("/b", &kind, payload),
            _ => {}
        }
        Ok(())
    }
    fn panel(&self, state: &Value, now: u64) -> Option<Panel> {
        let shown = state.as_u64()?;
        Some(Panel::new().metrics(
            "Echo",
            [Metric::new("last", shown), Metric::new("now", now)],
        ))
    }
}

#[test]
fn the_panel_follows_the_state_and_goes_away_with_it() {
    let mut host = Fake::default();
    host.message("x.y", "\"no number\"").unwrap();
    assert!(!host.files.contains_key(PANEL_PATH));
    host.message("x.y", "7").unwrap();
    let panel: Value = serde_json::from_slice(&host.files[PANEL_PATH]).unwrap();
    assert_eq!(
        panel,
        json!({"version": 1, "sections": [{"type": "metrics", "title": "Echo", "items": [
            {"name": "last", "value": 7}, {"name": "now", "value": 0}]}]})
    );
    host.message("x.y", "\"no number\"").unwrap();
    assert!(host.files[PANEL_PATH].is_empty());
}

#[test]
fn nesting_cannot_make_the_state_unreadable() {
    let mut host = Fake::default();
    for depth in [60, 65, 120, 5000] {
        for kind in ["x.y", PING] {
            let body = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            host.message(kind, &body).unwrap();
        }
    }
    host.message("x.y", "1").unwrap();
    let bodies = host.sent().1;
    assert!(bodies[0].starts_with("[[["));
    assert_eq!(bodies[2..].iter().filter(|b| b.starts_with('[')).count(), 0);
}

#[test]
fn events_of_adapters_reach_the_handler_and_unknown_ones_of_the_runtime_do_not() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    let payload = json!({"session": "a", "payload_json": "{"});
    host.wake("session.settled", payload.clone()).unwrap();
    host.wake("runtime.novelty", json!({})).unwrap();
    let (actions, bodies) = host.sent();
    assert_eq!(bodies, ["1", &payload.to_string()]);
    assert_eq!(actions[1]["args"]["kind"], "session.settled");
}

#[test]
fn answers_are_read_when_the_host_has_removed_the_ones_before() {
    let mut host = Fake::default();
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    let yes = json!({"status": "succeeded", "result": {}});
    for (n, removed) in [false, true, false, true, true].into_iter().enumerate() {
        host.message("x.y", &n.to_string()).unwrap();
        host.message("x.y", "\"other\"").unwrap();
        let (sent, bodies) = host.sent();
        assert_eq!(bodies[0], n.to_string());
        if removed {
            host.files.insert(INBOX_PATH.into(), Vec::new());
            host.inbox = 0;
        }
        // The wake for the first new row gets lost, but not the row.
        host.row(&sent[0], no.clone());
        host.answer(&sent[1], yes.clone());
        let timer = host.timers.pop().expect("the refusal was read");
        host.wake("runtime.timer", timer).unwrap();
        let (again, _) = host.sent();
        host.answer(&again[0], yes.clone());
    }
}

#[test]
fn a_state_from_before_rows_were_remembered_goes_on() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    let (sent, _) = host.sent();
    host.answer(&sent[0], json!({"status": "succeeded", "result": {}}));
    let state: Value = serde_json::from_slice(&host.files[STATE_PATH]).unwrap();
    let mut old = state.clone();
    old.as_object_mut().unwrap().remove("inbox_last").unwrap();
    host.files.insert(STATE_PATH.into(), old.to_string().into());
    host.message("x.y", "2").unwrap();
    let (sent, _) = host.sent();
    host.answer(&sent[0], json!({"status": "succeeded", "result": {}}));
    let state: Value = serde_json::from_slice(&host.files[STATE_PATH]).unwrap();
    assert_eq!(state["inbox_index"], 2);
    assert_eq!(state["pending"], json!({}));
}

#[test]
fn refused_messages_are_sent_again_in_order() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    host.message("x.y", "2").unwrap();
    let (first, _) = host.sent();
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    host.answer(&first[0], no.clone());
    host.message("x.y", "3").unwrap();
    host.answer(&first[1], no);
    assert!(host.sent().1.is_empty());
    assert_eq!(host.timers.len(), 1);
    let timer = host.timers.remove(0);
    host.wake("runtime.timer", timer).unwrap();
    // One of them is enough to see that the path is still closed.
    let (again, bodies) = host.sent();
    assert_eq!(bodies, ["1"]);
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    host.message("x.y", "4").unwrap();
    host.answer(&again[0], no);
    assert!(host.sent().1.is_empty());
    let timer = host.timers.remove(0);
    host.wake("runtime.timer", timer).unwrap();
    let (again, bodies) = host.sent();
    assert_eq!(bodies, ["1"]);
    let yes = json!({"status": "succeeded", "result": {}});
    host.answer(&again[0], yes.clone());
    let (rest, bodies) = host.sent();
    assert_eq!(bodies, ["2", "3", "4"]);
    for action in &rest {
        host.answer(action, yes.clone());
    }
    host.message("x.y", "5").unwrap();
    assert_eq!(host.sent().1, ["5"]);
    assert!(host.timers.is_empty());
}

#[test]
fn a_long_queue_goes_out_in_parts() {
    let mut host = Fake::default();
    let big = format!("\"{}\"", "x".repeat(BATCH / 4));
    host.message("x.y", "1").unwrap();
    let (first, _) = host.sent();
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    let yes = json!({"status": "succeeded", "result": {}});
    host.answer(&first[0], no.clone());
    for _ in 0..9 {
        host.message("x.y", &big).unwrap();
    }
    let timer = host.timers.remove(0);
    host.wake("runtime.timer", timer).unwrap();
    let (probe, _) = host.sent();
    host.answer(&probe[0], yes.clone());
    let (part, _) = host.sent();
    assert_eq!(part.len(), 4);
    // One of them is refused. It waits for the last one and goes with the next part.
    host.answer(&part[0], no);
    for action in &part[1..3] {
        host.answer(action, yes.clone());
    }
    assert!(host.sent().0.is_empty() && host.timers.is_empty());
    host.answer(&part[3], yes.clone());
    let (part, _) = host.sent();
    assert_eq!(part.len(), 4);
    for action in &part {
        host.answer(action, yes.clone());
    }
    let (rest, _) = host.sent();
    assert_eq!(rest.len(), 2);
    for action in &rest {
        host.answer(action, yes.clone());
    }
    host.message("x.y", "2").unwrap();
    assert_eq!(host.sent().1, ["2"]);
}

#[test]
fn one_that_never_arrives_keeps_no_other_back() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    host.message("x.y", "2").unwrap();
    let (first, _) = host.sent();
    let error = |retryable: bool| {
        json!({"status": "failed",
            "error": {"code": "unavailable", "message": "", "retryable": retryable}})
    };
    host.answer(&first[0], error(true));
    host.answer(&first[1], error(true));
    let timer = host.timers.remove(0);
    host.wake("runtime.timer", timer).unwrap();
    let (probe, _) = host.sent();
    host.answer(&probe[0], error(false));
    assert_eq!(host.sent().1, ["2"]);
    // Its outcome gets lost.
    host.message("x.y", "3").unwrap();
    host.now = 11 * LOST_AFTER + 1;
    host.message("x.y", "4").unwrap();
    assert_eq!(host.sent().1, ["3"]);
}

#[test]
fn a_path_closed_for_a_day_is_tried_once_a_second() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    host.message("x.y", "2").unwrap();
    let (first, _) = host.sent();
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    host.answer(&first[0], no.clone());
    host.answer(&first[1], no.clone());
    for _ in 0..TRIES + 1 {
        let timer = host.timers.remove(0);
        host.wake("runtime.timer", timer).unwrap();
        let (probe, bodies) = host.sent();
        assert_eq!(bodies, ["1"]);
        host.answer(&probe[0], no.clone());
    }
    // The first one is given up, and the other one waits for the next timer.
    assert!(host.sent().1.is_empty());
    let timer = host.timers.remove(0);
    host.wake("runtime.timer", timer).unwrap();
    assert_eq!(host.sent().1, ["2"]);
}

#[test]
fn a_lost_timer_keeps_no_message_back() {
    let mut host = Fake::default();
    host.message("x.y", "1").unwrap();
    let (first, _) = host.sent();
    let no = json!({"status": "failed",
        "error": {"code": "unavailable", "message": "", "retryable": true}});
    host.answer(&first[0], no);
    let timer = host.timers.remove(0);
    host.now = SECOND + LOST_AFTER;
    host.message("x.y", "2").unwrap();
    assert!(host.sent().1.is_empty(), "it may still come");
    host.now += 1;
    host.message("x.y", "3").unwrap();
    let (probe, bodies) = host.sent();
    assert_eq!(bodies, ["1"]);
    host.answer(&probe[0], json!({"status": "succeeded", "result": {}}));
    assert_eq!(host.sent().1, ["2", "3"]);
    host.wake("runtime.timer", timer).unwrap();
    assert!(host.sent().1.is_empty(), "each goes out once");
}
