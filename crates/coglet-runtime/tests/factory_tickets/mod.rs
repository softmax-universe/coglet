//! Actual compiled Factory over immutable inbox and transactional DB steps.
//! Test-only migration/ingress provisioning, not a production ticket transport.
use super::*;
use sha2::Digest;

pub struct TicketFactory {
    fx: Fx,
    inbox: String,
    seq: u64,
    pub owner: String,
}
// Shared by runtime guest tests and hub issuer/transport qualification. Each
// integration target intentionally uses only its own subset of these helpers.
#[allow(dead_code)]
impl TicketFactory {
    pub fn host<T>(
        &mut self,
        run: impl FnOnce(&mut RuntimeService, &mut Database, &Catalog, &[String]) -> T,
    ) -> T {
        let mut runtime = self.fx.service();
        let mut db = self.fx.db();
        let result = run(&mut runtime, &mut db, &self.fx.cat, &self.fx.grants);
        let (manifest, code) = self.deployment();
        self.fx.setup["inputs"]["trace_id"] = runtime
            .database_application_inbox(&db, &manifest, &code)
            .unwrap()
            .0;
        result
    }
    pub fn advance_to(&self, now: u64) {
        assert!(now >= self.fx.now.get());
        self.fx.now.set(now);
    }
    pub fn revoke_source_policy(&self) {
        self.fx
            .observer()
            .execute(
                "UPDATE objects SET status='revoked' WHERE id='factory-ticket-authority'",
                [],
            )
            .unwrap();
    }
    pub fn deployment(&self) -> (Value, BTreeMap<String, String>) {
        let code: BTreeMap<String, String> =
            serde_json::from_value(self.fx.setup["initial_files"].clone()).unwrap();
        (
            self.fx.manifest.clone(),
            code.into_iter()
                .filter(|(p, _)| p.starts_with("/code/"))
                .collect(),
        )
    }
    pub fn committed<T>(&self, read: impl FnOnce(&RuntimeService, &Database) -> T) -> T {
        read(&self.fx.service(), &self.fx.db())
    }

    pub fn new() -> Self {
        let fx = Fx::new(coglet_engine_wamr::COMPUTE_MODE);
        let owner = fx.event(0, "unused", "unused")["source"]
            .as_str()
            .unwrap()
            .to_owned();
        fx.observer().execute("INSERT INTO objects VALUES('factory-ticket-authority','policy','active',?1,1,10,10)",
            [serde_json::to_string(&vec![&owner]).unwrap()]).unwrap();
        let mut service = fx.service();
        let mut db = fx.db();
        let mut event = fx.event(0, "unused", "unused");
        event["kind"] = json!("factory.inspect");
        event["payload"] = json!({"id":"G1"});
        service.enqueue(event).unwrap();
        let step = fx
            .step(&mut service, &mut db, &Wamr::interpreter().allow_db())
            .unwrap()
            .unwrap();
        assert_eq!(step["journal"]["status"], "committed", "{step}");
        Self {
            fx,
            inbox: String::new(),
            seq: 0,
            owner,
        }
    }
    pub fn command(&mut self, ticket: &str, command: Value) -> Value {
        self.seq += 1;
        let mut event = self.fx.event(self.seq, "unused", "unused");
        event["kind"] = json!("factory.ticket");
        event["payload"] = json!({"owner":self.owner,"ticket":ticket,"command":command});
        let message = json!({"index":self.seq-1,"id":format!("{:032x}",self.seq+0x100),"sender":self.owner,"event":event});
        let after = format!("{}{message}\n", self.inbox);
        let mut service = self.fx.service();
        service.seal_boundary(&self.fx.setup["inputs"]["trace_id"], self.fx.now.get(), &[json!({
            "actor":format!("hub:{}","a".repeat(64)),"audit_id":format!("{:032x}",self.seq+0x200),
            "ticket":null,"method":"hub.inbox","target":C,"path":"/data/inbox.jsonl",
            "before":if self.inbox.is_empty() { Value::Null } else {json!(hex::encode(&self.inbox))},
            "after":hex::encode(&after)
        })]).unwrap();
        self.inbox = after;
        let next = json!(format!("{:032x}", self.seq + 0x300));
        service.start_segment(&next).unwrap();
        self.fx.setup["inputs"]["trace_id"] = next;
        // Reopen after admission, before guest consumption.
        drop(service);
        let mut service = self.fx.service();
        let mut db = self.fx.db();
        let step = self
            .fx
            .step(&mut service, &mut db, &Wamr::interpreter().allow_db())
            .unwrap()
            .unwrap();
        assert_eq!(step["journal"]["status"], "committed", "{step}");
        // Read the committed result, never the provisional return or request.
        let raw: String = self
            .fx
            .observer()
            .query_row(
                "SELECT data_json FROM objects WHERE id=?1 AND type='factory_ticket'",
                [format!(
                    "factory-ticket-{:x}",
                    sha2::Sha256::digest(serde_json::to_vec(&(&self.owner, ticket)).unwrap())
                )],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    }
}

#[test]
fn factory_ticket_runs_compiled_guest_and_survives_reopen() {
    let mut f = TicketFactory::new();
    let id = "f1".repeat(16);
    let submit = json!({"op":"submit","request":{"target":C,"base":"a".repeat(64),"goal":"toy change","expires_at":1000}});
    assert_eq!(f.command(&id, submit.clone())["state"], "queued");
    assert_eq!(f.command(&id, submit)["state"], "queued");
    assert_eq!(
        f.command(&id, json!({"op":"building"}))["state"],
        "building"
    );
    assert_eq!(
        f.command(&id, json!({"op":"trial"}))["state"],
        "gate_running"
    );
    let completion = json!({"candidate":"b".repeat(64),"proposal_sha256":"c".repeat(64),"reports_sha256":"d".repeat(64)});
    assert_eq!(
        f.command(&id, json!({"op":"done","completion":completion}))["state"],
        "done"
    );
    assert_eq!(
        f.command(&id, json!({"op":"result"}))["completion"],
        completion
    );
    let other = "f2".repeat(16);
    assert_eq!(f.command(&other, json!({"op":"submit","request":{"target":C,"base":"a".repeat(64),"goal":"second independent ticket","expires_at":1000}}))["state"], "queued");
    assert_eq!(
        f.command(&id, json!({"op":"result"}))["completion"],
        completion
    );
}
