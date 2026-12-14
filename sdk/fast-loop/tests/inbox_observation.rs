//! Observations delivered through the authenticated inbox (not the event router).
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted, FastLoop, State};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const COGLET: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ROUTER: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const STRANGER: &str = "hub:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const STATE: &str = "/data/fast-loop.json";
const CORR: &str = "0123456789abcdef0123456789abcdef";

struct Echo;
impl Controller for Echo {
    type Plan = String;
    type Obs = String;
    fn observation_kind(&self) -> &str {
        "probe.turn"
    }
    fn parse_observation(&self, payload: &Value) -> Option<String> {
        payload["text"].as_str().map(str::to_owned)
    }
    fn is_terminal(&self, _: &String) -> bool {
        false
    }
    fn decide(
        &self,
        _: &String,
        _: Option<&mut String>,
        _: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        Ok(None)
    }
    fn fallback(&self, _: &String) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &String, plan: Option<&String>) -> bool {
        plan.is_none()
    }
    fn plan_request(&self, obs: &String) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("prompt".into(), json!(obs));
        m
    }
    fn plan_correlation_id(&self, _: &String, event_correlation: &str) -> Option<String> {
        Some(event_correlation.to_owned())
    }
    fn parse_plan(&self, output: &Value) -> Option<String> {
        output["text"].as_str().map(str::to_owned)
    }
    fn plan_finished(&self, _: &String, _: &String) -> bool {
        false
    }
}

fn config() -> Config {
    Config {
        coglet: COGLET.into(),
        llm_sender: ROUTER.into(),
        route: "small".into(),
        tick_budget: 8,
        plan_ttl_ticks: 100,
        plan_timeout_ticks: 100,
        backoff_ticks: 1,
        action_deadline_us: 1_000_000,
        state_path: STATE.into(),
    }
}

#[derive(Default)]
struct Sim {
    files: BTreeMap<String, Vec<u8>>,
    llm: Vec<Vec<u8>>,
}
impl Host for Sim {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        if op == Operation::Llm {
            self.llm.push(bytes.to_vec());
        }
        0
    }
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        let offset = usize::try_from(offset).map_err(|_| HostError::InvalidArgument)?;
        Ok(self.files.get(path).map(|bytes| {
            bytes
                .get(offset..)
                .unwrap_or_default()
                .iter()
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn read_file(&mut self, path: &str) -> Result<Option<Vec<u8>>, HostError> {
        Ok(self.files.get(path).cloned())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}

fn line(index: u64, kind: &str, sender: &str, payload: Value, corr: &str) -> Vec<u8> {
    let event = json!({"source":sender,"kind":kind,"seq":index + 1,"logical_time":1,
        "payload":payload,"correlation_id":corr});
    let row = json!({"event":event,"id":format!("{:032x}", 0x3000 + index),"index":index,"sender":sender});
    let mut out = serde_json::to_vec(&row).unwrap();
    out.push(b'\n');
    out
}

fn wake_event(index: u64) -> Event {
    let value = json!({"source":COGLET,"kind":"runtime.inbox","seq":index + 100,"logical_time":1,
        "payload":{"index":index,"id":format!("{:032x}", 0x3000 + index)},
        "correlation_id":format!("{:032x}", 0x3000 + index)});
    // Match the SDK's typed event intake. Serializing serde_json::Value via
    // serde under arbitrary_precision represents numbers as private maps,
    // not profile integers (workspace feature unification enables it in CI).
    serde_json::from_value(value).unwrap()
}

fn run(fl: &FastLoop<Echo>, sim: &mut Sim, index: u64) {
    let mut host = Sim {
        files: sim.files.clone(),
        llm: vec![],
    };
    let mut ctx = Context::new(&mut host, index, 1, 7);
    fl.wake(&mut ctx, &[wake_event(index)]).unwrap();
    sim.files = host.files;
    sim.llm.extend(host.llm);
}
fn state(sim: &Sim) -> State<String> {
    serde_json::from_slice(&sim.files[STATE]).unwrap()
}

#[test]
fn authenticated_inbox_observation_ticks_and_keeps_its_correlation() {
    let fl = FastLoop::new(Echo, config()).with_inbox_observations(ROUTER);
    let mut sim = Sim::default();
    let mut inbox = line(0, "probe.turn", ROUTER, json!({"text":"hello"}), CORR);
    sim.files.insert("/data/inbox.jsonl".into(), inbox.clone());
    run(&fl, &mut sim, 0);
    assert_eq!(sim.llm.len(), 1, "one slow-path request");
    let request: Value = coglet_types::decode_typed("abi::llm-request", &sim.llm[0]).unwrap();
    assert_eq!(request["correlation_id"], CORR);
    assert_eq!(request["input"]["prompt"], "hello");
    let pending = state(&sim).pending.expect("awaiting reply").request_id;
    assert_eq!(request["id"], pending.as_str());

    inbox.extend(line(
        1,
        "llm.reply",
        ROUTER,
        json!({"request_id":pending,"status":"succeeded","output":{"text":"hi back"}}),
        CORR,
    ));
    sim.files.insert("/data/inbox.jsonl".into(), inbox);
    run(&fl, &mut sim, 1);
    let state = state(&sim);
    assert_eq!(state.plan.as_deref(), Some("hi back"));
    assert_eq!(state.stats.ticks, 1);
    assert_eq!(state.stats.ignored, 0);
}

#[test]
fn inbox_observation_from_any_other_sender_never_ticks() {
    let fl = FastLoop::new(Echo, config()).with_inbox_observations(ROUTER);
    let mut sim = Sim::default();
    sim.files.insert(
        "/data/inbox.jsonl".into(),
        line(0, "probe.turn", STRANGER, json!({"text":"hello"}), CORR),
    );
    run(&fl, &mut sim, 0);
    assert!(sim.llm.is_empty());
    let state = state(&sim);
    assert_eq!((state.stats.ticks, state.stats.ignored), (0, 1));
}

#[test]
fn inbox_observations_are_off_unless_enabled() {
    let fl = FastLoop::new(Echo, config());
    let mut sim = Sim::default();
    sim.files.insert(
        "/data/inbox.jsonl".into(),
        line(0, "probe.turn", ROUTER, json!({"text":"hello"}), CORR),
    );
    run(&fl, &mut sim, 0);
    assert!(sim.llm.is_empty());
    assert_eq!(state(&sim).stats.ignored, 1);
}
#[test]
fn cumulative_history_over_one_mib_preserves_unannounced_rows_and_restart_cursor() {
    let fl = FastLoop::new(Echo, config()).with_inbox_observations(ROUTER);
    let mut sim = Sim::default();
    let mut expected_offset = 0;
    for i in 0..300 {
        let row = line(
            i,
            "probe.turn",
            ROUTER,
            json!({"text":"x".repeat(4096)}),
            CORR,
        );
        expected_offset += row.len() as u64;
        sim.files
            .entry("/data/inbox.jsonl".into())
            .or_default()
            .extend(row);
        run(&fl, &mut sim, i);
        assert_eq!(state(&sim).inbox_offset, Some(expected_offset));
    }
    assert!(expected_offset > 1024 * 1024);
    let prefix = sim.files["/data/inbox.jsonl"].clone();
    for i in 300..303 {
        sim.files.get_mut("/data/inbox.jsonl").unwrap().extend(line(
            i,
            "probe.turn",
            ROUTER,
            json!({"text":"unread"}),
            CORR,
        ));
    }
    run(&fl, &mut sim, 300);
    assert_eq!(state(&sim).inbox_cursor, 301);
    assert_eq!(state(&sim).stats.ticks, 301);
    // Recreate the loop: only persisted state, not a process-local cursor.
    let restarted = FastLoop::new(Echo, config()).with_inbox_observations(ROUTER);
    run(&restarted, &mut sim, 302);
    assert_eq!(state(&sim).stats.ticks, 303);
    assert_eq!(state(&sim).stats.inbox_faults, 0);
    assert!(sim.files["/data/inbox.jsonl"].starts_with(&prefix));
    run(&restarted, &mut sim, 302);
    assert_eq!(state(&sim).stats.ticks, 303, "duplicate wakes do not rerun");
}

#[test]
fn legacy_cursor_migrates_and_missing_rows_remain_unread() {
    let fl = FastLoop::new(Echo, config()).with_inbox_observations(ROUTER);
    let mut sim = Sim::default();
    sim.files.insert(
        "/data/inbox.jsonl".into(),
        line(0, "probe.turn", ROUTER, json!({"text":"one"}), CORR),
    );
    run(&fl, &mut sim, 0);
    let mut legacy = state(&sim);
    legacy.inbox_offset = None;
    sim.files.insert(STATE.into(), legacy.to_bytes().unwrap());
    run(&fl, &mut sim, 1); // announced row not readable yet
    assert_eq!(state(&sim).inbox_cursor, 1);
    sim.files.get_mut("/data/inbox.jsonl").unwrap().extend(line(
        1,
        "probe.turn",
        ROUTER,
        json!({"text":"two"}),
        CORR,
    ));
    run(&fl, &mut sim, 1);
    assert_eq!(state(&sim).inbox_cursor, 2);
    assert_eq!(state(&sim).stats.ticks, 2);
    assert_eq!(
        state(&sim).inbox_offset,
        Some(sim.files["/data/inbox.jsonl"].len() as u64)
    );
}

#[test]
fn since_seq_cursor_returns_every_event_and_interrupts_running_task_losslessly() {
    use coglet_fast_loop::inbox::{InterruptCursor, WaitStatus};
    let mut sim = Sim::default();
    let mut inbox = line(0, "probe.turn", ROUTER, json!({"text":"ordinary"}), CORR);
    inbox.extend(line(1, "user.urgent", STRANGER, json!({}), CORR));
    inbox.extend(line(2, "world.urgent", ROUTER, json!({}), CORR));
    sim.files.insert("/data/inbox.jsonl".into(), inbox.clone());
    let mut ctx = Context::new(&mut sim, 0, 1, 7);
    let cursor = InterruptCursor::since_seq(&mut ctx, Some(0)).unwrap();
    let batch = cursor
        .wait_for_task_or_interrupt(&mut ctx, Some(2), false, |e| {
            e["source"] == ROUTER && e["kind"] == "world.urgent"
        })
        .unwrap();
    assert_eq!(batch.status, WaitStatus::Running);
    assert_eq!(
        batch.events.len(),
        2,
        "foreign/nonurgent events are not lost"
    );
    assert_eq!(batch.interrupting, vec![1]);
    assert_eq!(cursor.next_index, 1, "reading does not acknowledge effects");
    let replay = cursor
        .wait_for_task_or_interrupt(&mut ctx, Some(2), true, |e| e["kind"] == "world.urgent")
        .unwrap();
    assert_eq!(replay.events, batch.events);
    assert_eq!(
        replay.status,
        WaitStatus::Running,
        "interrupt wins over completion"
    );
    let saved = serde_json::to_vec(&batch.next).unwrap();
    let cursor: InterruptCursor = serde_json::from_slice(&saved).unwrap();
    assert_eq!(
        cursor
            .wait_for_task_or_interrupt(&mut ctx, Some(2), false, |_| true)
            .unwrap()
            .status,
        WaitStatus::Waiting
    );
    inbox.extend(line(3, "user.urgent", ROUTER, json!({}), CORR));
    ctx.write_file("/data/inbox.jsonl", &inbox).unwrap();
    let next = cursor
        .wait_for_task_or_interrupt(&mut ctx, Some(3), false, |_| true)
        .unwrap();
    assert_eq!(next.events.len(), 1);
    assert_eq!(next.next.next_index, 4);
    // Truncated/corrupt announced data must not acknowledge any prefix.
    assert!(
        cursor
            .wait_for_task_or_interrupt(&mut ctx, Some(4), false, |_| true)
            .is_err()
    );
    assert_eq!(cursor.next_index, 3);
}
