//! Real guest Context -> runtime StepHost, transactional checkpoint, WAL and replay.
//! The fixture engine calls the same guest wake as the opt-in Wasm entry point.
use coglet_guest_rust::{Context, Host, HostError, Operation};
use coglet_runtime::{Engine, EngineReport, Runtime, RuntimeService, StepHost};
use coglet_types::parcels::*;
use serde_json::{Value, json};
#[path = "../../../coglets/fast-loop-work/src/many.rs"]
#[allow(dead_code)]
mod many;

struct Bridge<'a>(&'a mut StepHost);
impl Host for Bridge<'_> {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        self.0
            .import(
                match op {
                    Operation::Emit => "emit",
                    Operation::Timer => "timer",
                    Operation::Llm => "llm",
                    Operation::Log => "log",
                },
                bytes,
            )
            .unwrap()
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        self.0
            .files
            .files()
            .get(path)
            .map(|s| hex::decode(s).map_err(|_| HostError::InvalidArgument))
            .transpose()
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.0
            .guest_write(path, bytes)
            .map_err(HostError::FileSystem)
    }
}
struct Guest;
impl Engine for Guest {
    fn execute(
        &mut self,
        input: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        let events: Vec<coglet_guest_rust::Event> =
            serde_json::from_value(input["events"].clone()).unwrap();
        let result = many::wake(
            &mut Context::new(
                &mut Bridge(host),
                input["step"].as_u64().unwrap(),
                input["logical_time"].as_u64().unwrap(),
                input["seed"].as_u64().unwrap(),
            ),
            &events,
        );
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: result.err().map(|e| {
                json!({"kind":"trap","error":{"code":"invalid_argument",
                "message":format!("{e:?}"),"retryable":false}})
            }),
        })
    }
}
fn cog(n: u8) -> String {
    format!("coglet:{n:064x}")
}
fn body(n: u8) -> String {
    format!("surface:{n:064x}")
}
fn config() -> many::Config {
    many::Config {
        brain: many::Brain {
            fast: cog(1),
            slow: cog(2),
            face: cog(3),
            factory: cog(4),
            memory: cog(5),
        },
        workers: (6..=7)
            .map(|n| many::Worker {
                coglet: cog(n),
                body: body(n),
                skills: vec!["build".into()],
            })
            .collect(),
    }
}
fn parcel(id: &str, x: i64) -> Parcel {
    Parcel {
        id: id.into(),
        skill: "build".into(),
        region: Region {
            space: "world".into(),
            min: [x, 0, 0],
            max: [x + 1, 1, 1],
        },
        resources: vec![format!("work:{id}")],
    }
}
fn event(source: &str, kind: &str, p: Value, seq: u64) -> Value {
    json!({"source":source,"kind":kind,"payload":p,"seq":seq,"logical_time":10,"correlation_id":"a".repeat(32)})
}
fn fixture(id: &str, path: &str, config: Value) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut f = cases[1]["steps"][0]["send"].clone();
    f["manifest"]["id"] = json!(id);
    f["manifest"]["subscriptions"] = json!([
        "many.submit",
        "many.cancel",
        "worker.receipt",
        "worker.assign",
        "worker.cancel",
        "body.receipt"
    ]);
    let caps = json!([
        "worker.assign",
        "worker.cancel",
        "many.report",
        "body.work",
        "body.cancel",
        "worker.receipt"
    ]);
    f["manifest"]["required_capabilities"] = caps.clone();
    f["manifest"]["exclusive_outputs"] = json!([]);
    f["manifest"]["budgets"]["host_bytes"] = json!(1048576);
    f["inputs"]["budgets"] = f["manifest"]["budgets"].clone();
    f["inputs"]["coglet"] = json!(id);
    f["inputs"]["grants"] = caps;
    f["initial_files"][path] = json!(hex::encode(serde_json::to_vec(&config).unwrap()));
    f
}
struct Rig {
    initial: Value,
    runtime: Runtime,
    step: u64,
    records: Vec<Value>,
}
impl Rig {
    fn new(f: Value) -> Self {
        Self {
            runtime: Runtime::from_fixture(&f).unwrap(),
            initial: f,
            step: 0,
            records: vec![],
        }
    }
    fn send(&mut self, source: &str, kind: &str, p: Value) -> Value {
        let mut input = self.initial["inputs"].clone();
        input["step"] = json!(self.step);
        input["logical_time"] = json!(10 + self.step);
        input["events"] = json!([event(source, kind, p, self.step)]);
        input["previous"] = self
            .records
            .last()
            .map_or(Value::Null, |r| r["record_hash"].clone());
        let r = self.runtime.step(&input, &mut Guest).unwrap();
        self.records.push(r.clone());
        self.step += 1;
        r
    }
    fn restart(&mut self) {
        self.runtime = serde_json::from_slice(&serde_json::to_vec(&self.runtime).unwrap()).unwrap();
    }
    fn replay(&self) {
        let mut fresh = Runtime::from_fixture(&self.initial).unwrap();
        let records: Vec<_> = self.records.iter().map(|r| r["journal"].clone()).collect();
        let hashes = fresh.replay(&records, &mut Guest).unwrap();
        assert_eq!(hashes.len(), self.records.len());
    }
}
fn actions(r: &Value, cap: &str) -> Vec<Value> {
    r["journal"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["capability"] == cap)
        .cloned()
        .collect()
}
fn committed(r: &Value) {
    assert_eq!(r["journal"]["status"], "committed", "{r}");
}
fn dispatcher() -> Rig {
    Rig::new(fixture(&cog(1), many::CONFIG, json!(config())))
}
fn worker(n: u8) -> Rig {
    Rig::new(fixture(
        &cog(n),
        many::WORKER_CONFIG,
        json!(many::WorkerConfig {
            coglet: cog(n),
            dispatcher: cog(1),
            memory: cog(5),
            body: body(n),
            skills: vec!["build".into()]
        }),
    ))
}
#[test]
fn dispatches_two_idle_workers_before_completion_with_one_memory_identity() {
    let mut d = dispatcher();
    let r = d.send(
        &cog(2),
        "many.submit",
        json!({"parcels":[parcel("a",0),parcel("b",1),parcel("c",2)]}),
    );
    committed(&r);
    let a = actions(&r, "worker.assign");
    assert_eq!(a.len(), 2);
    assert_ne!(a[0]["args"]["worker"], a[1]["args"]["worker"]);
    assert_eq!(a[0]["args"]["memory"], cog(5));
    assert_eq!(a[0]["args"]["memory"], a[1]["args"]["memory"]);
    for (i, n) in (6..=7).enumerate() {
        let mut w = worker(n);
        let r = w.send(&cog(1), "worker.assign", a[i]["args"].clone());
        committed(&r);
        let work = actions(&r, "body.work");
        assert_eq!(work.len(), 1);
        assert_eq!(work[0]["args"]["body"], body(n));
        assert_eq!(work[0]["args"]["assignment"]["memory"], cog(5));
        assert!(actions(&r, "worker.receipt").is_empty());
        w.restart();
        w.replay();
    }
    d.restart();
    d.replay();
}
fn body_receipt(a: &Value, action: &Value, outcome: Outcome) -> Value {
    json!({"receipt":{"assignment":a,"outcome":outcome},"action":action["id"]})
}
#[test]
fn independent_cancel_holds_resources_until_drain_and_other_limb_completes() {
    let mut d = dispatcher();
    let r = d.send(
        &cog(2),
        "many.submit",
        json!({"parcels":[parcel("a",0),parcel("b",1),parcel("c",2)]}),
    );
    let assigned = actions(&r, "worker.assign");
    let (a, b) = (&assigned[0]["args"], &assigned[1]["args"]);
    let (mut left, mut right) = (worker(6), worker(7));
    let la = actions(&left.send(&cog(1), "worker.assign", a.clone()), "body.work").remove(0);
    let rb = actions(
        &right.send(&cog(1), "worker.assign", b.clone()),
        "body.work",
    )
    .remove(0);
    let cancel = d.send(&cog(2), "many.cancel", a.clone());
    assert_eq!(actions(&cancel, "worker.cancel").len(), 1);
    assert!(actions(&cancel, "worker.assign").is_empty());
    let lc = actions(
        &left.send(&cog(1), "worker.cancel", a.clone()),
        "body.cancel",
    )
    .remove(0);
    d.restart();
    left.restart();
    right.restart();
    // Work completion is not the cancel barrier; spoofed or wrong action IDs
    // cannot free a limb either. Reservation survives both guest restarts.
    for (source, p) in [
        (body(6), body_receipt(a, &la, Outcome::Completed)),
        (body(7), body_receipt(a, &lc, Outcome::Drained)),
        (body(6), body_receipt(a, &la, Outcome::Drained)),
    ] {
        assert!(actions(&left.send(&source, "body.receipt", p), "worker.receipt").is_empty());
    }
    let spoof = d.send(
        &cog(7),
        "worker.receipt",
        json!({"assignment":a,"outcome":"drained"}),
    );
    assert!(actions(&spoof, "many.report").is_empty());
    assert!(actions(&spoof, "worker.assign").is_empty());
    // The unaffected limb really finishes through its body -> worker -> brain.
    let receipt = actions(
        &right.send(
            &body(7),
            "body.receipt",
            body_receipt(b, &rb, Outcome::Completed),
        ),
        "worker.receipt",
    )
    .remove(0);
    let done = d.send(&cog(7), "worker.receipt", receipt["args"].clone());
    assert_eq!(actions(&done, "many.report")[0]["args"]["completed"], 1);
    let next = actions(&done, "worker.assign");
    assert_eq!(next.len(), 1);
    assert_eq!(
        next[0]["args"]["worker"],
        cog(7),
        "cancelling left limb stays reserved"
    );
    let next = next[0]["args"].clone();
    let nc = actions(
        &right.send(&cog(1), "worker.assign", next.clone()),
        "body.work",
    )
    .remove(0);
    // Old, duplicate, mismatched and cross-limb receipts cannot free this flight.
    for (source, r) in [
        (cog(7), receipt["args"].clone()),
        (cog(6), json!({"assignment":next,"outcome":"completed"})),
        (cog(7), {
            let mut n = next.clone();
            n["lease"] = json!(999);
            json!({"assignment":n,"outcome":"completed"})
        }),
    ] {
        let r = d.send(&source, "worker.receipt", r);
        assert!(actions(&r, "many.report").is_empty());
    }
    assert!(
        actions(
            &right.send(
                &body(7),
                "body.receipt",
                body_receipt(b, &rb, Outcome::Completed)
            ),
            "worker.receipt"
        )
        .is_empty()
    );
    let drained = actions(
        &left.send(
            &body(6),
            "body.receipt",
            body_receipt(a, &lc, Outcome::Drained),
        ),
        "worker.receipt",
    )
    .remove(0);
    let report = d.send(&cog(6), "worker.receipt", drained["args"].clone());
    assert_eq!(actions(&report, "many.report")[0]["args"]["completed"], 1);
    assert!(
        actions(
            &left.send(
                &body(6),
                "body.receipt",
                body_receipt(a, &lc, Outcome::Drained)
            ),
            "worker.receipt"
        )
        .is_empty()
    );
    let receipt = actions(
        &right.send(
            &body(7),
            "body.receipt",
            body_receipt(&next, &nc, Outcome::Completed),
        ),
        "worker.receipt",
    )
    .remove(0);
    let done = d.send(&cog(7), "worker.receipt", receipt["args"].clone());
    assert_eq!(actions(&done, "many.report")[0]["args"]["completed"], 2);
    for rig in [&d, &left, &right] {
        rig.replay();
    }
}
#[test]
fn overlapping_spatial_or_work_parcels_and_replayed_ids_are_refused_atomically() {
    let mut d = dispatcher();
    let mut same_tool = parcel("b", 2);
    same_tool.resources = parcel("a", 0).resources;
    for ps in [
        vec![parcel("a", 0), parcel("b", 0)],
        vec![parcel("a", 0), same_tool],
    ] {
        let r = d.send(&cog(2), "many.submit", json!({"parcels":ps}));
        assert_eq!(r["journal"]["status"], "aborted");
        assert!(actions(&r, "worker.assign").is_empty());
    }
    let r = d.send(&cog(2), "many.submit", json!({"parcels":[parcel("a",0)]}));
    committed(&r);
    assert_eq!(actions(&r, "worker.assign").len(), 1);
    d.restart();
    let r = d.send(&cog(2), "many.submit", json!({"parcels":[parcel("a",4)]}));
    assert_eq!(r["journal"]["status"], "aborted");
    // A cancelling spatial/resource reservation cannot be resubmitted under a new ID.
    let a = d.records[d.records.len() - 2]["journal"]["actions"][0]["args"].clone();
    d.send(&cog(2), "many.cancel", a);
    let r = d.send(&cog(2), "many.submit", json!({"parcels":[parcel("new",0)]}));
    assert_eq!(r["journal"]["status"], "aborted");
    d.replay();
}
#[test]
fn installed_sources_and_capabilities_are_required_and_worker_replays_are_fenced() {
    let mut d = dispatcher();
    let p = json!({"parcels":[parcel("a",0)]});
    let r = d.send(&cog(9), "many.submit", p.clone());
    committed(&r);
    assert!(actions(&r, "worker.assign").is_empty());
    let a = actions(&d.send(&cog(2), "many.submit", p), "worker.assign").remove(0)["args"].clone();
    let mut w = worker(6);
    assert!(actions(&w.send(&cog(9), "worker.assign", a.clone()), "body.work").is_empty());
    let mut wrong = a.clone();
    wrong["memory"] = json!(cog(9));
    assert!(actions(&w.send(&cog(1), "worker.assign", wrong), "body.work").is_empty());
    let mut wrong = a.clone();
    wrong["parcel"]["skill"] = json!("uninstalled");
    assert!(actions(&w.send(&cog(1), "worker.assign", wrong), "body.work").is_empty());
    let work = actions(&w.send(&cog(1), "worker.assign", a.clone()), "body.work").remove(0);
    let r = w.send(
        &body(6),
        "body.receipt",
        body_receipt(&a, &work, Outcome::Completed),
    );
    assert_eq!(actions(&r, "worker.receipt").len(), 1);
    w.restart();
    assert!(actions(&w.send(&cog(1), "worker.assign", a), "body.work").is_empty());
    w.replay();
    // Host refusal aborts both the new checkpoint and all staged assignments.
    let mut denied = dispatcher();
    denied.initial["inputs"]["grants"] = json!([]);
    let r = denied.send(&cog(2), "many.submit", json!({"parcels":[parcel("x",0)]}));
    assert_eq!(r["journal"]["status"], "aborted");
    assert!(actions(&r, "worker.assign").is_empty());
}
#[test]
fn durable_service_reopens_inflight_cancellation_and_replays_identically() {
    let f = fixture(&cog(1), many::CONFIG, json!(config()));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("brain.wal");
    let mut service = RuntimeService::open(&path, &f, 8).unwrap();
    service
        .enqueue(event(
            &cog(2),
            "many.submit",
            json!({"parcels":[parcel("a",0),parcel("b",1)]}),
            0,
        ))
        .unwrap();
    let r = service.run_next(&f["inputs"], &mut Guest).unwrap().unwrap();
    let a = actions(&r, "worker.assign").remove(0)["args"].clone();
    service
        .enqueue(event(&cog(2), "many.cancel", a.clone(), 1))
        .unwrap();
    let r = service.run_next(&f["inputs"], &mut Guest).unwrap().unwrap();
    assert_eq!(actions(&r, "worker.cancel").len(), 1);
    drop(service);
    let mut service = RuntimeService::open(&path, &f, 8).unwrap();
    service
        .enqueue(event(
            &cog(6),
            "worker.receipt",
            json!({"assignment":a,"outcome":"completed"}),
            2,
        ))
        .unwrap();
    let r = service.run_next(&f["inputs"], &mut Guest).unwrap().unwrap();
    assert!(actions(&r, "many.report").is_empty());
    assert!(actions(&r, "worker.assign").is_empty());
    let mut fresh = Runtime::from_fixture(&f).unwrap();
    assert_eq!(
        fresh.replay(service.records(), &mut Guest).unwrap().len(),
        3
    );
}
#[test]
fn cancellation_crossing_a_terminal_receipt_still_gets_its_own_drain() {
    let mut d = dispatcher();
    let mut w = worker(6);
    let a = actions(
        &d.send(&cog(2), "many.submit", json!({"parcels":[parcel("a",0)]})),
        "worker.assign",
    )
    .remove(0)["args"]
        .clone();
    let work = actions(&w.send(&cog(1), "worker.assign", a.clone()), "body.work").remove(0);
    let completed = actions(
        &w.send(
            &body(6),
            "body.receipt",
            body_receipt(&a, &work, Outcome::Completed),
        ),
        "worker.receipt",
    )
    .remove(0);
    d.send(&cog(2), "many.cancel", a.clone());
    let late = d.send(&cog(6), "worker.receipt", completed["args"].clone());
    assert!(actions(&late, "many.report").is_empty());
    w.restart();
    let cancel = actions(&w.send(&cog(1), "worker.cancel", a.clone()), "body.cancel").remove(0);
    let drained = actions(
        &w.send(
            &body(6),
            "body.receipt",
            body_receipt(&a, &cancel, Outcome::Drained),
        ),
        "worker.receipt",
    )
    .remove(0);
    let r = d.send(&cog(6), "worker.receipt", drained["args"].clone());
    assert_eq!(actions(&r, "many.report")[0]["args"]["completed"], 0);
    d.replay();
    w.replay();
}
#[test]
fn capability_matching_fills_specialized_and_flexible_idle_workers() {
    let mut c = config();
    c.workers[0].skills.push("dig".into());
    let mut d = Rig::new(fixture(&cog(1), many::CONFIG, json!(c)));
    let mut dig = parcel("dig", 1);
    dig.skill = "dig".into();
    let r = d.send(
        &cog(2),
        "many.submit",
        json!({"parcels":[parcel("build",0),dig]}),
    );
    let a = actions(&r, "worker.assign");
    assert_eq!(a.len(), 2);
    assert_eq!(a[0]["args"]["worker"], cog(7));
    assert_eq!(a[1]["args"]["worker"], cog(6));
    d.replay();
}
