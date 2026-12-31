use super::*;
#[path = "audit_limits_tests.rs"]
mod limits;
use coglet_guest_rust::{Action, Operation};
use std::collections::BTreeMap;
const OWNER: &str = "/user/example/cogent/main";
const FACE: &str = "/user/example/runtimes/one/babybear";
const TARGET: &str = "/user/example/cogent/main/cogent-opt";
#[derive(Default)]
struct Disk {
    files: BTreeMap<String, Vec<u8>>,
    actions: Vec<Action>,
    step: u64,
}
impl Host for Disk {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if matches!(op, Operation::Emit) {
            self.actions.push(Action::from_cbor(bytes).unwrap());
        }
        0
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(p).map(|b| {
            let at = b.len().min(offset as usize);
            b[at..b.len().min(at + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), b.into());
        Ok(())
    }
}
impl Disk {
    fn new() -> Self {
        let mut d = Self::default();
        d.put(
            "/code/manifest.json",
            json!({"id":format!("coglet:{}", "1".repeat(64))}),
        );
        d.put("/code/settings.json", config());
        d
    }
    fn put(&mut self, p: &str, v: Value) {
        self.files.insert(p.into(), v.to_string().into_bytes());
    }
    fn wake(&mut self, kind: &str, payload: Value) {
        self.step += 1;
        let event: Event = serde_json::from_value(json!({"source":format!("surface:{}", "2".repeat(64)),
            "kind":kind,"seq":self.step,"logical_time":self.step,"payload":payload,"correlation_id":"3".repeat(32)})).unwrap();
        let step = self.step;
        crate::cogent::wake(&mut Context::new(self, step, step, 7), &[event]).unwrap();
    }
    fn hears(&mut self, from: &str, kind: &str, body: Value) {
        self.wake(
            "router.message",
            json!({"sender_path":from,"kind":kind,"payload_json":body.to_string()}),
        );
    }
    fn settle(&mut self, id: &str, status: &str) {
        self.put("/data/inbox.jsonl", Value::Null);
        let row = json!({"id":format!("row-{}",self.step),"event":{"payload":{"id":id,"status":status,"error":{"code":"permission_denied"}}}});
        self.files
            .insert("/data/inbox.jsonl".into(), format!("{row}\n").into_bytes());
        self.wake("runtime.inbox", json!({}));
    }
    fn sent(&mut self) -> (String, Value, Value) {
        assert_eq!(self.actions.len(), 1);
        let a = self.actions.remove(0);
        assert_eq!(a.capability, "router.send");
        let args = serde_json::to_value(a.args).unwrap();
        let body = serde_json::from_str(args["payload_json"].as_str().unwrap()).unwrap();
        (a.id, args, body)
    }
}
fn config() -> Value {
    json!({"helpers":{TARGET:"Optimizer"},"audit_summary":{"owner":OWNER,"target":TARGET,"observers":[FACE]}})
}
fn request(n: u64) -> Value {
    json!({"number":n,"audit_report":{"measured_turns":7,"covered_sources":1,"unavailable_metrics":["turn_age","prompt_bytes","model_rounds","reply_class","heard_shape","cogent_sync"],"patches_verified":0,"patches_unverified":2,"scheduled_receipts":1}})
}
#[test]
fn report_routes_without_model_and_settles_after_restart() {
    let mut d = Disk::new();
    for n in 1..=2 {
        d.hears(FACE, "cogent.ask", request(n));
        let (id, args, body) = d.sent();
        assert_eq!(args["target_path"], TARGET);
        assert_eq!(args["kind"], "cogent_opt.audit_summary");
        assert_eq!(body["owner"], OWNER);
        assert_eq!(body["seq"], n);
        assert_eq!(body["measured_turns"], 7);
        d = Disk {
            files: d.files,
            step: d.step,
            ..Default::default()
        };
        d.settle(&id, if n == 1 { "succeeded" } else { "failed" });
        let (_, args, body) = d.sent();
        assert_eq!(args["target_path"], FACE);
        assert_eq!(body["number"], n);
        assert_eq!(
            body["audit_summary"]["status"],
            if n == 1 { "sent" } else { "failed" }
        );
        d.hears(FACE, "cogent.ask", request(n));
        assert!(d.actions.is_empty());
    }
}
#[test]
fn corrupt_audit_state_does_not_block_conversation_outcomes() {
    for configured in [true, false] {
        let mut d = Disk::new();
        d.hears(
            FACE,
            "cogent.ask",
            json!({"number":42,"ask":{"text":"Hello"}}),
        );
        assert_eq!(d.actions.len(), 1);
        let model = d.actions.remove(0);
        assert_eq!(model.capability, "chat.complete");
        d.files.insert(STATE.into(), b"bad".to_vec());
        if !configured {
            d.put("/code/settings.json", json!({}));
        }
        let row = json!({"id":"conversation-result","event":{"payload":{
            "id":model.id,"status":"ok","result":{"payload_json":json!({"text":"Hello back"}).to_string()}
        }}});
        d.files
            .insert("/data/inbox.jsonl".into(), format!("{row}\n").into_bytes());
        d.wake("runtime.inbox", json!({}));
        let (_, args, body) = d.sent();
        assert_eq!(args["target_path"], FACE);
        assert_eq!(body["number"], 42);
        assert_eq!(body["say"], "Hello back");
        let talk: Value = crate::talk::read(&mut Context::new(&mut d, 99, 99, 7)).unwrap();
        assert!(talk["waiting"].as_array().unwrap().is_empty());
        // Repeated wakes cannot reply twice or repair/reset the audit cursor.
        d.wake("runtime.inbox", json!({}));
        assert!(d.actions.is_empty());
        assert_eq!(d.files[STATE], b"bad");
        if configured {
            // Audit safety still fails closed rather than starting again at seq 1.
            let event: Event = serde_json::from_value(json!({
                "source":format!("surface:{}", "2".repeat(64)),"kind":"router.message",
                "seq":99,"logical_time":99,"payload":{},"correlation_id":"3".repeat(32)
            }))
            .unwrap();
            assert!(
                heard(
                    &mut Context::new(&mut d, 99, 99, 7),
                    &json!({}),
                    FACE,
                    "cogent.ask",
                    &request(1).to_string(),
                    &event
                )
                .is_err()
            );
            assert!(d.actions.is_empty());
            assert_eq!(d.files[STATE], b"bad");
        }
    }
}

#[test]
fn closed_bounds_sender_kind_target_and_direct_event_refusals() {
    for change in [
        json!({"measured_turns":-1}),
        json!({"covered_sources":65536}),
        json!({"patches_verified":65536}),
        json!({"raw":"not allowed"}),
        json!({"owner":"/other"}),
        json!({"seq":99}),
        json!({"unavailable_metrics":["made_up"]}),
        json!({"unavailable_metrics":["turn_age","turn_age"]}),
    ] {
        let mut d = Disk::new();
        let mut r = request(1);
        r["audit_report"]
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        d.hears(FACE, "cogent.ask", r);
        assert!(d.actions.is_empty());
    }
    for (from, kind) in [
        ("/user/other/face", "cogent.ask"),
        (TARGET, "cogent.ask"),
        (FACE, "helper.answer"),
        (FACE, "vulcan.ask"),
    ] {
        let mut d = Disk::new();
        d.hears(from, kind, request(1));
        assert!(d.actions.is_empty());
    }
    for target in ["/other", "/user/example/cogent/main/elsewhere"] {
        let mut d = Disk::new();
        let mut c = config();
        c["audit_summary"]["target"] = json!(target);
        d.put("/code/settings.json", c);
        d.hears(FACE, "cogent.ask", request(1));
        assert!(d.actions.is_empty());
    }
    let mut d = Disk::new();
    d.wake("cogent.ask", request(1));
    assert!(d.actions.is_empty());
    let mut r = request(1);
    r["extra"] = json!(true);
    d.hears(FACE, "cogent.ask", r);
    assert!(d.actions.is_empty());
    let mut c = config();
    c["helpers"] = json!({});
    d.put("/code/settings.json", c);
    d.hears(FACE, "cogent.ask", request(1));
    assert!(d.actions.is_empty());
}
