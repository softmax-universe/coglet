//! Real guest Context -> runtime StepHost, transactional checkpoint, WAL and replay.
//! The fixture engine calls the same guest wake as the opt-in Wasm entry point.
use coglet_guest_rust::{Context, Host, HostError, Operation};
use coglet_runtime::{Engine, EngineReport, Runtime, RuntimeService, StepHost};
use coglet_types::parcels::*;
use serde_json::{Value, json};
#[path = "../../../../coglets/fast-loop-work/src/actor.rs"]
#[allow(dead_code)]
mod actor;
#[path = "../../../../coglets/fast-loop-work/src/many.rs"]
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
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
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

fn connected(path: &std::path::Path) -> coglet_runtime::many_bodies::Composition {
    use coglet_runtime::many_bodies::{Composition, Config};
    let c: Config = serde_json::from_value(json!(config())).unwrap();
    let setups = [
        (cog(1), dispatcher().initial),
        (cog(6), worker(6).initial),
        (cog(7), worker(7).initial),
    ]
    .into_iter()
    .collect();
    Composition::open(path, c, setups).unwrap()
}
fn pump(c: &mut coglet_runtime::many_bodies::Composition) {
    for _ in 0..32 {
        if c.next_target().is_none() {
            return;
        }
        c.step(&mut Guest, 100).unwrap();
    }
    panic!("routing did not quiesce");
}
type ActiveBodies = std::collections::BTreeMap<String, coglet_runtime::many_bodies::BodyCommand>;
fn publish_all(c: &mut coglet_runtime::many_bodies::Composition, active: &mut ActiveBodies) {
    let commands = c.commands().to_vec();
    for cmd in commands.iter().filter(|c| !c.attempted) {
        c.publish(
            &cmd.worker,
            cmd.action["id"].as_str().unwrap(),
            || Ok(100),
            |cmd| {
                if cmd.action["capability"] == "body.work" {
                    assert!(active.insert(cmd.body.clone(), cmd.clone()).is_none());
                } else {
                    assert_eq!(
                        active[&cmd.body].action["args"]["assignment"],
                        cmd.action["args"]["assignment"]
                    );
                }
                Ok(())
            },
        )
        .unwrap();
    }
}
fn acknowledge(
    c: &mut coglet_runtime::many_bodies::Composition,
    cmd: &coglet_runtime::many_bodies::BodyCommand,
    outcome: Outcome,
    active: &mut ActiveBodies,
) {
    c.receipt(
        &cmd.body,
        Receipt {
            assignment: serde_json::from_value(cmd.action["args"]["assignment"].clone()).unwrap(),
            outcome,
        },
        cmd.action["id"].as_str().unwrap(),
    )
    .unwrap();
    assert!(active.remove(&cmd.body).is_some());
}
#[test]
fn connected_production_routes_concurrent_bodies_cancel_drain_and_shared_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("composition.wal");
    let mut c = connected(&path);
    let mut active = ActiveBodies::new();
    // Host ownership applies across independent compositions, not just config
    // equality within a dispatcher. No second WAL may acquire the same bodies.
    let cfg = serde_json::from_value(json!(config())).unwrap();
    let setups = [
        (cog(1), dispatcher().initial),
        (cog(6), worker(6).initial),
        (cog(7), worker(7).initial),
    ]
    .into_iter()
    .collect();
    assert!(
        coglet_runtime::many_bodies::Composition::open(
            &dir.path().join("competitor.wal"),
            cfg,
            setups
        )
        .is_err()
    );
    let left_gate = coglet_runtime::OutputGate::new_closed();
    let right_gate = coglet_runtime::OutputGate::new_closed();
    c.bind_output(&body(6), left_gate.clone()).unwrap();
    c.bind_output(&body(7), right_gate.clone()).unwrap();
    // A rejected wake is consumed and journaled, never a permanent inbox poison.
    c.submit(vec![parcel("overlap-a", 0), parcel("overlap-b", 0)])
        .unwrap();
    pump(&mut c);
    assert!(c.commands().is_empty());
    assert_eq!(c.journals()[0]["journal"]["status"], "aborted");
    c.submit(vec![parcel("connected-a", 0), parcel("connected-b", 1)])
        .unwrap();
    pump(&mut c);
    assert_eq!(c.commands().len(), 2);
    let work = c.commands().to_vec();
    let a: Assignment =
        serde_json::from_value(work[0].action["args"]["assignment"].clone()).unwrap();
    // Closed gate and unpublished receipts cannot bypass host custody.
    assert!(
        c.publish(
            &work[0].worker,
            work[0].action["id"].as_str().unwrap(),
            || Ok(100),
            |_| panic!("closed gate published")
        )
        .is_err()
    );
    assert!(!c.commands()[0].attempted);
    assert!(
        c.receipt(
            &work[0].body,
            Receipt {
                assignment: a.clone(),
                outcome: Outcome::Completed
            },
            work[0].action["id"].as_str().unwrap()
        )
        .is_err()
    );
    left_gate.enable().unwrap();
    right_gate.enable().unwrap();
    publish_all(&mut c, &mut active);
    assert_eq!(active.len(), 2);
    // Both executions remain outstanding together, in persistent host state.
    assert!(c.commands().iter().all(|c| c.attempted));
    assert!(c.memory(&cog(1)).unwrap().is_empty());
    drop(c);
    let cfg = serde_json::from_value(json!(config())).unwrap();
    let setups = [
        (cog(1), dispatcher().initial),
        (cog(6), worker(6).initial),
        (cog(7), worker(7).initial),
    ]
    .into_iter()
    .collect();
    assert!(
        coglet_runtime::many_bodies::Composition::open(
            &dir.path().join("takeover.wal"),
            cfg,
            setups
        )
        .is_err()
    );
    let mut c = connected(&path);
    assert_eq!(c.commands().len(), 2);
    assert!(c.commands().iter().all(|c| c.attempted));
    c.bind_output(&body(6), left_gate.clone()).unwrap();
    c.bind_output(&body(7), right_gate.clone()).unwrap();
    c.cancel(&a).unwrap();
    pump(&mut c);
    assert_eq!(c.commands().len(), 3);
    let cancel = c.commands()[2].clone();
    assert_eq!(cancel.body, work[0].body);
    assert_eq!(cancel.action["capability"], "body.cancel");
    publish_all(&mut c, &mut active);
    // The other body's terminal receipt proceeds while the first drains.
    acknowledge(&mut c, &work[1], Outcome::Completed, &mut active);
    assert_eq!(active.len(), 1);
    pump(&mut c);
    assert_eq!(c.memory(&cog(2)).unwrap().len(), 1);
    assert!(
        c.receipt(
            &work[0].body,
            Receipt {
                assignment: a,
                outcome: Outcome::Completed
            },
            work[0].action["id"].as_str().unwrap()
        )
        .is_err()
    );
    acknowledge(&mut c, &cancel, Outcome::Drained, &mut active);
    assert!(active.is_empty());
    pump(&mut c);
    assert_eq!(c.memory(&cog(4)).unwrap().len(), 2);
    // Reuse the drained limb and retain completed results from both workers.
    c.submit(vec![parcel("connected-c", 2)]).unwrap();
    pump(&mut c);
    publish_all(&mut c, &mut active);
    let last = c.commands().last().unwrap().clone();
    assert_eq!(last.worker, work[0].worker);
    acknowledge(&mut c, &last, Outcome::Completed, &mut active);
    pump(&mut c);
    let reports = c.memory(&cog(1)).unwrap().to_vec();
    assert_eq!(reports.len(), 3);
    for id in 1..=5 {
        assert_eq!(c.memory(&cog(id)).unwrap(), reports);
    }
    for cmd in &work {
        assert!(
            reports
                .iter()
                .any(|r| r["receipt"]["assignment"]["worker"] == cmd.worker
                    && r["receipt"]["outcome"] == "completed")
        );
    }
    assert!(c.memory(&cog(6)).is_err());
    assert!(
        c.journals()
            .iter()
            .skip(1)
            .all(|r| r["journal"]["status"] == "committed")
    );
    drop(c);
    let mut reopened = connected(&path);
    assert_eq!(reopened.memory(&cog(3)).unwrap(), reports);
    assert!(reopened.next_target().is_none());
    assert!(
        reopened
            .publish(
                &last.worker,
                last.action["id"].as_str().unwrap(),
                || Ok(100),
                |_| panic!("repeated output")
            )
            .is_err()
    );
    reopened.bind_output(&body(6), left_gate).unwrap();
    reopened.bind_output(&body(7), right_gate).unwrap();
    reopened.submit(vec![parcel("ordered", 5)]).unwrap();
    pump(&mut reopened);
    let ordered = reopened.commands().last().unwrap().clone();
    let assignment = serde_json::from_value(ordered.action["args"]["assignment"].clone()).unwrap();
    reopened.cancel(&assignment).unwrap();
    pump(&mut reopened);
    let stop = reopened.commands().last().unwrap().clone();
    assert!(
        reopened
            .publish(
                &stop.worker,
                stop.action["id"].as_str().unwrap(),
                || Ok(100),
                |_| panic!("cancel before work")
            )
            .is_err()
    );
    publish_all(&mut reopened, &mut active);
    acknowledge(&mut reopened, &stop, Outcome::Drained, &mut active);
    pump(&mut reopened);
    assert!(
        reopened
            .publish(
                &ordered.worker,
                ordered.action["id"].as_str().unwrap(),
                || Ok(100),
                |_| panic!("work after drain")
            )
            .is_err()
    );
    reopened.submit(vec![parcel("expired", 6)]).unwrap();
    pump(&mut reopened);
    let expired = reopened.commands().last().unwrap().clone();
    let deadline = expired.action["deadline"].as_u64().unwrap();
    assert!(
        reopened
            .publish(
                &expired.worker,
                expired.action["id"].as_str().unwrap(),
                || Ok(deadline),
                |_| panic!("expired output")
            )
            .is_err()
    );
    assert!(active.is_empty());
}

#[test]
fn full_ingress_preserves_dispatch_receipt_and_isolated_drain_progress() {
    // Separate installed identities allow this regression to run concurrently
    // with the existing composition ownership/custody regression.
    let dir = tempfile::tempdir().unwrap();
    let mut installation = json!({"config": config(), "setups": {
        cog(1): dispatcher().initial,
        cog(6): worker(6).initial,
        cog(7): worker(7).initial,
    }})
    .to_string();
    for n in 1..=7 {
        installation = installation.replace(&cog(n), &cog(n + 20));
        installation = installation.replace(&body(n), &body(n + 20));
    }
    // Configuration files are hex encoded in Runtime fixtures.
    let mut installation: Value = serde_json::from_str(&installation).unwrap();
    for setup in installation["setups"].as_object_mut().unwrap().values_mut() {
        for (path, bytes) in setup["initial_files"].as_object_mut().unwrap() {
            if !path.ends_with(".json") {
                continue;
            }
            let mut raw = String::from_utf8(hex::decode(bytes.as_str().unwrap()).unwrap()).unwrap();
            for n in 1..=7 {
                raw = raw.replace(&cog(n), &cog(n + 20));
                raw = raw.replace(&body(n), &body(n + 20));
            }
            *bytes = json!(hex::encode(raw));
        }
    }
    let mut c = coglet_runtime::many_bodies::Composition::open(
        &dir.path().join("full.wal"),
        serde_json::from_value(installation["config"].clone()).unwrap(),
        serde_json::from_value(installation["setups"].clone()).unwrap(),
    )
    .unwrap();
    let stale = Assignment {
        worker: cog(26),
        body: body(26),
        memory: cog(25),
        lease: 99,
        parcel: parcel("stale", 9),
    };
    c.submit(vec![parcel("full-a", 0), parcel("full-b", 1)])
        .unwrap();
    for _ in 1..MAX_PARCELS {
        c.cancel(&stale).unwrap();
    }
    assert_eq!(c.cancel(&stale).unwrap_err(), "inbox full");
    c.step(&mut Guest, 100).unwrap(); // Previously poisoned forever here.
    assert_eq!(c.journals().len(), 1);
    assert_eq!(c.journals()[0]["journal"]["status"], "committed");
    assert_eq!(c.cancel(&stale).unwrap_err(), "inbox full");
    for _ in 0..MAX_PARCELS + MAX_WORKERS {
        if c.next_target().is_none() {
            break;
        }
        c.step(&mut Guest, 100).unwrap();
    }
    assert!(c.next_target().is_none());
    assert_eq!(c.commands().len(), 2);
    for n in 26..=27 {
        let gate = coglet_runtime::OutputGate::new_closed();
        gate.enable().unwrap();
        c.bind_output(&body(n), gate).unwrap();
    }
    let mut active = ActiveBodies::new();
    publish_all(&mut c, &mut active);
    let work = c.commands().to_vec();
    let a: Assignment =
        serde_json::from_value(work[0].action["args"]["assignment"].clone()).unwrap();
    c.cancel(&a).unwrap();
    pump(&mut c);
    let cancel = c.commands().last().unwrap().clone();
    publish_all(&mut c, &mut active);
    for _ in 0..MAX_PARCELS {
        c.cancel(&stale).unwrap();
    }
    assert_eq!(c.cancel(&stale).unwrap_err(), "inbox full");
    // The cancelled body cannot use its old work receipt to skip its drain.
    assert!(
        c.receipt(
            &work[0].body,
            Receipt {
                assignment: a,
                outcome: Outcome::Completed
            },
            work[0].action["id"].as_str().unwrap(),
        )
        .is_err()
    );
    acknowledge(&mut c, &work[1], Outcome::Completed, &mut active);
    assert!(active.contains_key(&work[0].body));
    // Receipt routing must also work with 128 ingress wakes still ahead of it.
    for _ in 0..MAX_PARCELS {
        c.step(&mut Guest, 100).unwrap();
    }
    pump(&mut c);
    assert_eq!(c.memory(&cog(21)).unwrap().len(), 1);
    assert_eq!(
        c.memory(&cog(21)).unwrap()[0]["receipt"]["assignment"]["worker"],
        work[1].worker
    );
    for _ in 0..MAX_PARCELS {
        c.cancel(&stale).unwrap();
    }
    acknowledge(&mut c, &cancel, Outcome::Drained, &mut active);
    for _ in 0..MAX_PARCELS {
        c.step(&mut Guest, 100).unwrap();
    }
    pump(&mut c);
    assert!(active.is_empty());
    let reports = c.memory(&cog(21)).unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1]["receipt"]["outcome"], "drained");
    assert_eq!(
        reports[1]["receipt"]["assignment"]["worker"],
        work[0].worker
    );
    assert!(c.memory(&cog(26)).is_err());
}
#[test]
fn long_lived_composition_retains_bounded_journals_below_the_wal_limit() {
    // Each runtime record carries full file snapshots (hundreds of KiB). The
    // composition used to retain every one, so sequential builds across two
    // bodies exhausted the 64 MiB materialized-state budget with
    // `resource_exhausted: materialized WAL state too large`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.wal");
    // Independent installed identities avoid the process-lifetime body/WAL
    // ownership fence used by the other composition tests. A realistic static
    // guest file makes the old full-record accumulation exceed 65 MB without
    // changing MAX_PARCELS or any live assignment/replay fences.
    let mut installation = json!({"config": config(), "setups": {
        cog(1): dispatcher().initial,
        cog(6): worker(6).initial,
        cog(7): worker(7).initial,
    }})
    .to_string();
    for n in 1..=7 {
        installation = installation.replace(&cog(n), &cog(n + 40));
        installation = installation.replace(&body(n), &body(n + 40));
    }
    let mut installation: Value = serde_json::from_str(&installation).unwrap();
    for setup in installation["setups"].as_object_mut().unwrap().values_mut() {
        for (path, bytes) in setup["initial_files"].as_object_mut().unwrap() {
            if path.ends_with(".json") {
                let mut raw =
                    String::from_utf8(hex::decode(bytes.as_str().unwrap()).unwrap()).unwrap();
                for n in 1..=7 {
                    raw = raw.replace(&cog(n), &cog(n + 40));
                    raw = raw.replace(&body(n), &body(n + 40));
                }
                *bytes = json!(hex::encode(raw));
            }
        }
        setup["initial_files"]["/code/static.bin"] = json!("ab".repeat(256 * 1024));
    }
    let config: coglet_runtime::many_bodies::Config =
        serde_json::from_value(installation["config"].clone()).unwrap();
    let setups: std::collections::BTreeMap<String, Value> =
        serde_json::from_value(installation["setups"].clone()).unwrap();
    let mut c =
        coglet_runtime::many_bodies::Composition::open(&path, config.clone(), setups.clone())
            .unwrap();
    let mut active = ActiveBodies::new();
    for n in 46..=47 {
        let gate = coglet_runtime::OutputGate::new_closed();
        gate.enable().unwrap();
        c.bind_output(&body(n), gate).unwrap();
    }
    let mut steps = 0usize;
    for round in 0..CYCLES {
        c.submit(vec![
            parcel(&format!("long-a-{round}"), 0),
            parcel(&format!("long-b-{round}"), 1),
        ])
        .unwrap();
        pump(&mut c);
        publish_all(&mut c, &mut active);
        let issued: Vec<_> = c
            .commands()
            .iter()
            .filter(|c| {
                active
                    .get(&c.body)
                    .is_some_and(|a| a.action["id"] == c.action["id"])
            })
            .cloned()
            .collect();
        assert_eq!(issued.len(), 2, "round {round}");
        for cmd in &issued {
            acknowledge(&mut c, cmd, Outcome::Completed, &mut active);
        }
        pump(&mut c);
        steps += 1;
        assert!(c.journals().len() <= 256);
    }
    assert_eq!(steps, CYCLES);
    let before = c.memory(&cog(43)).unwrap().to_vec();
    assert_eq!(before.len(), 2 * CYCLES);
    assert_eq!(c.journals().len(), 256, "exercise oldest-summary eviction");
    assert!(c.journals().iter().all(|r| {
        r["journal"].get("input_files").is_none()
            && r["journal"].get("output_files").is_none()
            && r["journal"].get("failure").is_none()
            && r["journal"].get("logs").is_none()
    }));
    let summaries = c.journals().to_vec();
    let wal = std::fs::metadata(&path).unwrap().len();
    assert!(wal < 64 * 1024 * 1024, "WAL grew to {wal} bytes");
    drop(c);
    // Recovery from the bounded WAL reproduces the same shared memory.
    let reopened = coglet_runtime::many_bodies::Composition::open(&path, config, setups).unwrap();
    assert_eq!(reopened.memory(&cog(43)).unwrap(), before);
    assert_eq!(reopened.journals(), summaries);
    assert!(reopened.next_target().is_none());
    eprintln!("long-lived WAL bytes after {CYCLES} rounds: {wal}");
}
// Stays under MAX_PARCELS / 2 bodies so only WAL retention is exercised.
const CYCLES: usize = 40;
