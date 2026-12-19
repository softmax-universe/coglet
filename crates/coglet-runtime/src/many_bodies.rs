//! Connected, trusted-local composition for the private parcel application.
//!
//! The caller installs one brain and 1..=16 workers, supplies engines, and binds
//! existing adapter output gates. This is routing, not a source of grants or
//! adapter authority. All guest execution still passes through Runtime/StepHost.
//! One WAL atomically retains guest snapshots, routed inboxes, body commands and
//! shared memory. Output attempts are persisted before publication and never
//! retried automatically (a crash can leave an unknown outcome). Adapters must
//! supply exact terminal receipts, including a separate cancel drain.
use crate::{DurableStore, Engine, OutputGate, Result, Runtime};
use coglet_types::parcels::{Assignment, MAX_PARCELS, MAX_WORKERS, Outcome, Receipt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex, OnceLock, Weak},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brain {
    pub fast: String,
    pub slow: String,
    pub face: String,
    pub factory: String,
    pub memory: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worker {
    pub coglet: String,
    pub body: String,
    pub skills: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub brain: Brain,
    pub workers: Vec<Worker>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Member {
    runtime: Runtime,
    inputs: Value,
    step: u64,
    previous: Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Delivery {
    target: String,
    source: String,
    kind: String,
    payload: Value,
}
/// A committed command to one adapter. IDs are scoped by worker identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BodyCommand {
    pub worker: String,
    pub body: String,
    pub action: Value,
    pub attempted: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Flight {
    assignment: Assignment,
    work: String,
    cancel: Option<String>,
    terminal: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct State {
    config: Config,
    setups: BTreeMap<String, Value>,
    members: BTreeMap<String, Member>,
    inbox: VecDeque<Delivery>,
    commands: Vec<BodyCommand>,
    flights: BTreeMap<String, Flight>,
    assignments: BTreeMap<String, (Assignment, bool)>,
    memory: Vec<Value>,
    journals: Vec<Value>,
    seq: u64,
    time: u64,
}
// Ingress cannot consume the internal reserve. At most MAX_WORKERS bodies
// are outstanding; dispatch/receipt wakes replace one another as they advance.
// Keep this in the same transactional inbox so routing never commits partially.
const INTERNAL_INBOX_LIMIT: usize = MAX_PARCELS + MAX_WORKERS;

// The composition WAL retains a bounded, compacted audit trail of runtime
// records. Full records (snapshots, events, actions) are never retained here:
// each Member's Runtime already owns its live ABI chain/state, and the WAL
// frame must stay far below the materialized-state limit however many wakes a
// long-lived composition processes. Oldest summaries are evicted first.
const JOURNAL_RETENTION: usize = 256;

/// Reduce a runtime step result to a fixed-shape summary (hash chain links,
/// status and counts); idempotent so legacy full records compact on reopen.
fn compact_journal(record: &Value) -> Value {
    let j = &record["journal"];
    let mut out = serde_json::Map::new();
    for k in [
        "version",
        "trace_id",
        "coglet",
        "step",
        "logical_time",
        "previous",
        "before_hash",
        "input_hash",
        "output_hash",
        "record_hash",
        "status",
    ] {
        if !j[k].is_null() {
            out.insert(k.into(), j[k].clone());
        }
    }
    // Failure messages and profile details are guest-controlled and unbounded:
    // status plus the fixed hash chain is the retained audit trail.
    for k in ["events", "actions", "timers", "llm_requests"] {
        if let Some(n) = j[k]
            .as_array()
            .map(Vec::len)
            .or_else(|| j[format!("{k}_len")].as_u64().map(|n| n as usize))
        {
            out.insert(format!("{k}_len"), json!(n));
        }
    }
    json!({"state_hash":record["state_hash"],"record_hash":record["record_hash"],"journal":out})
}

// Immutable process-lifetime body-to-WAL bindings complement the adapter gate.
// Dropping an unresolved owner permits only the SAME WAL to recover, never a
// competing composition. Cross-process custody remains the supervisor's job.
type Owners = Mutex<BTreeMap<String, (std::path::PathBuf, Weak<()>)>>;
static OWNERS: OnceLock<Owners> = OnceLock::new();

pub struct Composition {
    state: State,
    store: DurableStore,
    gates: BTreeMap<String, Arc<OutputGate>>,
    _ownership: Arc<()>,
}
fn decode<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.clone()).map_err(|e| e.to_string())
}
fn principal(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
impl Composition {
    /// `setups` are ordinary Runtime setup documents for fast and each worker.
    /// Effective grants/budgets are pinned from each trusted setup's `inputs`.
    /// Reopening requires byte-equivalent setups/config; gates start detached.
    pub fn open(path: &Path, config: Config, setups: BTreeMap<String, Value>) -> Result<Self> {
        let brain = [
            &config.brain.fast,
            &config.brain.slow,
            &config.brain.face,
            &config.brain.factory,
            &config.brain.memory,
        ];
        if !(1..=MAX_WORKERS).contains(&config.workers.len())
            || brain
                .iter()
                .enumerate()
                .any(|(i, id)| !principal(id, "coglet:") || brain[..i].contains(id))
            || config.workers.iter().enumerate().any(|(i, w)| {
                !principal(&w.coglet, "coglet:")
                    || !principal(&w.body, "surface:")
                    || brain.contains(&&w.coglet)
                    || w.skills.is_empty()
                    || w.skills.len() > 32
                    || w.skills.iter().enumerate().any(|(i, s)| {
                        !coglet_types::parcels::bounded(s) || w.skills[..i].contains(s)
                    })
                    || config.workers[..i]
                        .iter()
                        .any(|p| p.body == w.body || p.coglet == w.coglet)
            })
            || setups.len() != config.workers.len() + 1
        {
            return Err("invalid composition installation".into());
        }
        let mut members = BTreeMap::new();
        for id in
            std::iter::once(&config.brain.fast).chain(config.workers.iter().map(|w| &w.coglet))
        {
            let setup = setups.get(id).ok_or("missing installed runtime")?;
            if setup["manifest"]["id"] != *id || setup["inputs"]["coglet"] != *id {
                return Err("installed identity mismatch".into());
            }
            let (path, expected) = if id == &config.brain.fast {
                (
                    "/code/many-bodies.json",
                    serde_json::to_value(&config).unwrap(),
                )
            } else {
                let w = config.workers.iter().find(|w| &w.coglet == id).unwrap();
                (
                    "/code/body-worker.json",
                    json!({"coglet":id,"dispatcher":config.brain.fast,"memory":config.brain.memory,"body":w.body,"skills":w.skills}),
                )
            };
            let raw = hex::decode(
                setup["initial_files"][path]
                    .as_str()
                    .ok_or("missing role configuration")?,
            )
            .map_err(|e| e.to_string())?;
            if serde_json::from_slice::<Value>(&raw).map_err(|e| e.to_string())? != expected {
                return Err("role configuration mismatch".into());
            }
            members.insert(
                id.clone(),
                Member {
                    runtime: Runtime::from_fixture(setup)?,
                    inputs: setup["inputs"].clone(),
                    step: 0,
                    previous: Value::Null,
                },
            );
        }
        let mut store = DurableStore::open(path)?;
        let wal = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
        let ownership = Arc::new(());
        let mut owners = OWNERS
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| "body registry poisoned")?;
        if config.workers.iter().any(|w| {
            owners
                .get(&w.body)
                .is_some_and(|(bound, live)| bound != &wal || live.upgrade().is_some())
        }) {
            return Err("conflict: body already owned".into());
        }
        let state = if let Some(saved) = store.state() {
            let state: State = decode(saved)?;
            if state.config != config || state.setups != setups {
                return Err("composition installation changed".into());
            }
            let mut state = state;
            let excess = state.journals.len().saturating_sub(JOURNAL_RETENTION);
            state.journals.drain(..excess);
            state.journals = state.journals.iter().map(compact_journal).collect();
            state
        } else {
            let state = State {
                config,
                setups,
                members,
                inbox: VecDeque::new(),
                commands: vec![],
                flights: BTreeMap::new(),
                assignments: BTreeMap::new(),
                memory: vec![],
                journals: vec![],
                seq: 0,
                time: 0,
            };
            store.commit(
                &serde_json::to_value(&state).map_err(|e| e.to_string())?,
                None,
            )?;
            state
        };
        for w in &state.config.workers {
            owners.insert(w.body.clone(), (wal.clone(), Arc::downgrade(&ownership)));
        }
        Ok(Self {
            state,
            store,
            gates: BTreeMap::new(),
            _ownership: ownership,
        })
    }
    fn commit(&mut self, next: State) -> Result<()> {
        self.store.commit(
            &serde_json::to_value(&next).map_err(|e| e.to_string())?,
            None,
        )?;
        self.state = next;
        Ok(())
    }
    /// Bind the supervisor's existing gate; this API never enables a gate.
    pub fn bind_output(&mut self, body: &str, gate: Arc<OutputGate>) -> Result<()> {
        if !self.state.config.workers.iter().any(|w| w.body == body)
            || self.gates.contains_key(body)
        {
            return Err("unknown or already bound body".into());
        }
        self.gates.insert(body.into(), gate);
        Ok(())
    }
    /// Trusted-local slow-loop ingress. Source is derived from installation.
    pub fn submit(&mut self, parcels: Vec<coglet_types::parcels::Parcel>) -> Result<()> {
        self.enqueue_slow("many.submit", json!({"parcels":parcels}))
    }
    pub fn cancel(&mut self, assignment: &Assignment) -> Result<()> {
        self.enqueue_slow("many.cancel", serde_json::to_value(assignment).unwrap())
    }
    fn enqueue_slow(&mut self, kind: &str, payload: Value) -> Result<()> {
        if self.state.inbox.len() >= MAX_PARCELS {
            return Err("inbox full".into());
        }
        let mut next = self.state.clone();
        next.inbox.push_back(Delivery {
            target: next.config.brain.fast.clone(),
            source: next.config.brain.slow.clone(),
            kind: kind.into(),
            payload,
        });
        self.commit(next)
    }
    /// Run one routed wake. Returns false when idle; engines never see a body
    /// handle. The caller selects the engine by `next_target` (e.g. NativeEngine).
    pub fn next_target(&self) -> Option<&str> {
        self.state.inbox.front().map(|d| d.target.as_str())
    }
    pub fn step(&mut self, engine: &mut impl Engine, logical_time: u64) -> Result<bool> {
        if logical_time < self.state.time {
            return Err("composition clock rollback".into());
        }
        let mut next = self.state.clone();
        next.time = logical_time;
        let Some(d) = next.inbox.pop_front() else {
            return Ok(false);
        };
        let m = next
            .members
            .get_mut(&d.target)
            .ok_or("uninstalled target")?;
        let mut input = m.inputs.clone();
        input["step"] = json!(m.step);
        input["previous"] = m.previous.clone();
        input["logical_time"] = json!(logical_time);
        input["events"] = json!([{"source":d.source,"kind":d.kind,"payload":d.payload,"seq":next.seq,"logical_time":logical_time,"correlation_id":"a".repeat(32)}]);
        let record = m.runtime.step(&input, engine)?;
        m.step = m.step.checked_add(1).ok_or("step exhausted")?;
        m.previous = record["record_hash"].clone();
        next.seq = next.seq.checked_add(1).ok_or("sequence exhausted")?;
        if record["journal"]["status"] == "committed" {
            for a in record["journal"]["actions"]
                .as_array()
                .ok_or("missing actions")?
            {
                Self::route(&mut next, &d.target, a)?;
            }
        }
        // Each guest retains its ABI chain; the outer WAL is the composition's
        // atomic transaction, including routing and memory effects.
        next.journals.push(compact_journal(&record));
        if next.journals.len() > JOURNAL_RETENTION {
            let excess = next.journals.len() - JOURNAL_RETENTION;
            next.journals.drain(..excess);
        }
        self.commit(next)?;
        Ok(true)
    }
    fn route(s: &mut State, source: &str, action: &Value) -> Result<()> {
        if action["coglet"] != source {
            return Err("action source mismatch".into());
        }
        let cap = action["capability"].as_str().ok_or("missing capability")?;
        let p = &action["args"];
        let fast = &s.config.brain.fast;
        let target = match cap {
            "worker.assign" | "worker.cancel" if source == fast => {
                let a: Assignment = decode(p)?;
                Self::worker(s, &a)?;
                if cap == "worker.assign" {
                    if s.assignments
                        .values()
                        .any(|(old, _)| old.parcel.id == a.parcel.id)
                        || s.assignments.len() >= MAX_PARCELS
                    {
                        return Err("assignment reused or capacity exceeded".into());
                    }
                    s.assignments
                        .insert(a.parcel.id.clone(), (a.clone(), false));
                } else {
                    let issued = s
                        .assignments
                        .get_mut(&a.parcel.id)
                        .ok_or("unknown cancellation")?;
                    if issued.0 != a || issued.1 {
                        return Err("cancellation mismatch".into());
                    }
                    issued.1 = true;
                }
                a.worker
            }
            "body.work" | "body.cancel" => {
                let a: Assignment = decode(&p["assignment"])?;
                Self::worker(s, &a)?;
                if !s
                    .assignments
                    .get(&a.parcel.id)
                    .is_some_and(|(issued, cancelling)| {
                        issued == &a && (cap != "body.cancel" || *cancelling)
                    })
                {
                    return Err("body command has no dispatcher assignment".into());
                }
                if source != a.worker || p["body"] != a.body {
                    return Err("body ownership refused".into());
                }
                let id = action["id"].as_str().ok_or("missing action id")?.to_owned();
                if cap == "body.work" {
                    if s.flights
                        .get(source)
                        .is_some_and(|f| !f.terminal || f.assignment.lease >= a.lease)
                        || s.flights.iter().any(|(w, f)| {
                            w != source && !f.terminal && f.assignment.parcel.conflicts(&a.parcel)
                        })
                    {
                        return Err("conflict: body or parcel busy".into());
                    }
                    s.flights.insert(
                        source.into(),
                        Flight {
                            assignment: a.clone(),
                            work: id,
                            cancel: None,
                            terminal: false,
                        },
                    );
                } else {
                    let f = s.flights.get_mut(source).ok_or("no body flight")?;
                    if f.assignment != a || f.cancel.is_some() {
                        return Err("cancel flight mismatch".into());
                    }
                    f.cancel = Some(id);
                    f.terminal = false;
                }
                s.commands.push(BodyCommand {
                    worker: source.into(),
                    body: a.body,
                    action: action.clone(),
                    attempted: false,
                });
                return Ok(());
            }
            "worker.receipt" => {
                let r: Receipt = decode(p)?;
                if source != r.assignment.worker
                    || !s
                        .flights
                        .get(source)
                        .is_some_and(|f| f.assignment == r.assignment && f.terminal)
                {
                    return Err("unverified worker receipt".into());
                }
                fast.clone()
            }
            "many.report" if source == fast && p["memory"] == s.config.brain.memory => {
                let r: Receipt = decode(&p["receipt"])?;
                if !s
                    .flights
                    .get(&r.assignment.worker)
                    .is_some_and(|f| f.assignment == r.assignment && f.terminal)
                    || s.memory.iter().any(|p| {
                        p["receipt"]["assignment"] == action["args"]["receipt"]["assignment"]
                    })
                {
                    return Err("unverified or duplicate report".into());
                }
                if s.memory.len() >= MAX_PARCELS {
                    return Err("memory full".into());
                }
                s.memory.push(p.clone());
                return Ok(());
            }
            _ => return Err("unsupported composition output".into()),
        };
        if s.inbox.len() >= INTERNAL_INBOX_LIMIT {
            return Err("inbox full".into());
        }
        s.inbox.push_back(Delivery {
            target,
            source: source.into(),
            kind: cap.into(),
            payload: p.clone(),
        });
        Ok(())
    }
    fn worker(s: &State, a: &Assignment) -> Result<()> {
        if a.lease == 0
            || !a.parcel.valid()
            || a.memory != s.config.brain.memory
            || !s.config.workers.iter().any(|w| {
                w.coglet == a.worker && w.body == a.body && w.skills.contains(&a.parcel.skill)
            })
        {
            return Err("assignment ownership refused".into());
        }
        Ok(())
    }
    pub fn commands(&self) -> &[BodyCommand] {
        &self.state.commands
    }
    /// One nonblocking adapter publication under the existing output guard.
    /// Persisted attempts are never offered again, even after publication error.
    /// `clock` samples trusted runtime logical time under publication custody.
    /// `send` must retain the adapter's ordinary grant/catalog/epoch checks.
    pub fn publish(
        &mut self,
        worker: &str,
        action: &str,
        clock: impl FnOnce() -> Result<u64>,
        send: impl FnOnce(&BodyCommand) -> Result<()>,
    ) -> Result<()> {
        let i = self
            .state
            .commands
            .iter()
            .position(|c| c.worker == worker && c.action["id"] == action && !c.attempted)
            .ok_or("command unavailable")?;
        let cmd = &self.state.commands[i];
        let f = self.state.flights.get(worker).ok_or("no current flight")?;
        let a: Assignment = decode(&cmd.action["args"]["assignment"])?;
        if f.terminal || f.assignment != a {
            return Err("obsolete body command".into());
        }
        if cmd.action["capability"] == "body.cancel" {
            if f.cancel.as_deref() != Some(action)
                || !self
                    .state
                    .commands
                    .iter()
                    .any(|c| c.worker == worker && c.action["id"] == f.work && c.attempted)
            {
                return Err("cancel requires original work publication attempt".into());
            }
        } else if f.work != action {
            return Err("work flight mismatch".into());
        }
        let gate = self
            .gates
            .get(&self.state.commands[i].body)
            .ok_or("output gate detached")?
            .clone();
        let mut next = self.state.clone();
        next.commands[i].attempted = true;
        if !gate.is_open() {
            return Err("output gate closed".into());
        }
        self.commit(next)?;
        gate.publish(|| {
            let now = clock()?;
            let deadline = self.state.commands[i].action["deadline"]
                .as_u64()
                .ok_or("invalid deadline")?;
            if now < self.state.time || now >= deadline {
                return Err("body command expired or clock rolled back".into());
            }
            send(&self.state.commands[i])
        })?
    }
    /// Called by the trusted adapter connection identified by `body`. Never
    /// accept this method's identity from a guest payload or untrusted network.
    pub fn receipt(&mut self, body: &str, receipt: Receipt, action: &str) -> Result<()> {
        Self::worker(&self.state, &receipt.assignment)?;
        let a = &receipt.assignment;
        let f = self.state.flights.get(&a.worker).ok_or("no flight")?;
        let expected = match receipt.outcome {
            Outcome::Drained => f.cancel.as_deref(),
            Outcome::Completed | Outcome::Failed if f.cancel.is_none() => Some(f.work.as_str()),
            _ => None,
        };
        if body != a.body
            || f.assignment != *a
            || f.terminal
            || expected != Some(action)
            || !self
                .state
                .commands
                .iter()
                .any(|c| c.worker == a.worker && c.action["id"] == action && c.attempted)
        {
            return Err("body receipt mismatch".into());
        }
        let mut next = self.state.clone();
        if next.inbox.len() >= INTERNAL_INBOX_LIMIT {
            return Err("inbox full".into());
        }
        next.flights.get_mut(&a.worker).unwrap().terminal = true;
        next.inbox.push_back(Delivery {
            target: a.worker.clone(),
            source: body.into(),
            kind: "body.receipt".into(),
            payload: json!({"receipt":receipt,"action":action}),
        });
        self.commit(next)
    }
    /// All four brain services read the same stored reports. Workers cannot read
    /// via this service API. This local identity selector is not authentication.
    pub fn memory(&self, brain_service: &str) -> Result<&[Value]> {
        let b = &self.state.config.brain;
        if ![&b.fast, &b.slow, &b.face, &b.factory, &b.memory].contains(&&brain_service.to_owned())
        {
            return Err("not a brain service".into());
        }
        Ok(&self.state.memory)
    }
    /// Bounded compacted summaries (newest last) of the most recent runtime
    /// records; see `JOURNAL_RETENTION`. Full records are not retained.
    pub fn journals(&self) -> &[Value] {
        &self.state.journals
    }
}
