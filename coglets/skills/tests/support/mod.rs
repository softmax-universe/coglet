//! One recorded scenario, shared by the native and the compiled (WAMR/Wasmtime) qualification.
#![allow(dead_code)]

use coglet_guest_rust::{Context, Event, Host, HostError, Operation, TimerRequest};
use coglet_skills::{
    MemStore, Outcome, ScopeProfile, SearchRequest, SkillKind, SkillOrigin, SkillPath, SkillRecord,
    SkillStatus, SkillsEngine, SkillsIn, TOMBSTONE_BYTES,
};
use coglet_skills_guest::{INBOX, REPLIES, wake};
use coglet_skills_host::prepare_factory_admit;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const SOURCE: &str = "coglet:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
pub const SEED: u64 = 42;
pub type Files = BTreeMap<String, Vec<u8>>;

pub fn profile(v: &Value) -> coglet_types::Value {
    use coglet_types::Value as C;
    match v {
        Value::Null => C::Null,
        Value::Bool(b) => C::Bool(*b),
        Value::Number(n) => match n.as_u64() {
            Some(u) => C::Integer(u.into()),
            None => C::Integer(n.as_i64().expect("integer").into()),
        },
        Value::String(s) => C::Text(s.clone()),
        Value::Array(a) => C::Array(a.iter().map(profile).collect()),
        Value::Object(m) => C::Map(
            m.iter()
                .map(|(k, v)| (C::Text(k.clone()), profile(v)))
                .collect(),
        ),
    }
}

pub fn timer_from(bytes: &[u8]) -> (String, u64) {
    let t: TimerRequest = coglet_types::decode_profile(bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    (t.id, t.at)
}

/// Transactional native host: a failed step publishes nothing.
#[derive(Clone, Default)]
pub struct Mem {
    pub files: Files,
    pub timers: Vec<(String, u64)>,
}
impl Host for Mem {
    fn call(&mut self, operation: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(operation, Operation::Timer, "timers are the only effect");
        self.timers.push(timer_from(bytes));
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
        Ok(self.files.get(path).map(|b| {
            b.iter()
                .skip(offset as usize)
                .take(limit)
                .copied()
                .collect()
        }))
    }
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), HostError> {
        assert!(path.starts_with("/data/") && path != INBOX, "{path}");
        self.files.insert(path.into(), bytes.to_vec());
        Ok(())
    }
}

pub struct Outcome1 {
    pub ok: bool,
    pub files: Files,
    pub timers: Vec<(String, u64)>,
}

pub fn native_step(files: Files, events: &[Value], step: u64, time: u64) -> Outcome1 {
    let events: Vec<Event> = events
        .iter()
        .map(|e| profile(e).deserialized().unwrap())
        .collect();
    let before = Mem {
        files,
        timers: vec![],
    };
    let mut staged = before.clone();
    let ok = wake(&mut Context::new(&mut staged, step, time, SEED), &events).is_ok();
    let host = if ok { staged } else { before };
    Outcome1 {
        ok,
        files: host.files,
        timers: host.timers,
    }
}

/// Appends one inbox row and returns the wake announcing it.
pub fn inbox_row(files: &mut Files, n: u64, payload: Value) -> Value {
    let id = format!("{n:032x}");
    let event = json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"skills.command","payload":payload,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":SOURCE,"event":event});
    let inbox = files.entry(INBOX.into()).or_default();
    inbox.extend(serde_json::to_vec(&row).unwrap());
    inbox.push(b'\n');
    json!({"source":SOURCE,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})
}

pub const DENSE_ROWS: u64 = 81;

/// Rows of about 60 KiB of small values, together past the guest's skip bound, then a `Summary`.
pub fn dense_backlog(files: &mut Files) -> Vec<Value> {
    let pad = vec![0; 30_000];
    (0..DENSE_ROWS)
        .map(|n| {
            let payload = if n + 1 == DENSE_ROWS {
                json!({"version":1,"command":"Summary"})
            } else {
                json!({"version":1,"command":"Summary","pad":pad})
            };
            inbox_row(files, n, payload)
        })
        .collect()
}

pub fn envelope(command: &SkillsIn) -> Value {
    json!({"version":1,"command":serde_json::to_value(command).unwrap()})
}

pub fn record(path: &str, description: &str) -> SkillRecord {
    let sp = SkillPath::parse(path).unwrap();
    SkillRecord {
        path: path.into(),
        canonical_path: sp.canonical_path().into(),
        category: sp.category().into(),
        title: sp.canonical_path().replace('/', " "),
        description: description.into(),
        tags: vec![],
        kind: SkillKind::Recipe,
        params_schema: json!({"type":"object"}),
        scope: ScopeProfile::default(),
        optional_ops: vec![],
        deps: vec![],
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: None,
        runtime_target: None,
        inline_payload: Some("payload".into()),
    }
}

/// A packaged base with two skills; `/data` tombstones the record of one removed upstream.
pub fn initial_files() -> Files {
    let mut base = MemStore::new();
    for path in ["web/keep", "web/old"] {
        SkillsEngine::new()
            .put_skill(&mut base, record(path, "fetch pages"), None)
            .unwrap();
    }
    let mut files: Files = base
        .files
        .into_iter()
        .map(|(p, b)| (format!("/code/skills-base/{p}"), b))
        .collect();
    files.insert("/data/skills/web/old.json".into(), TOMBSTONE_BYTES.to_vec());
    files
}

pub fn factory_put() -> SkillsIn {
    let blobs = tempfile::tempdir().unwrap();
    let proposal =
        json!({"format":"memory.skills.recipe.v1","skill_name":"git pr","steps":["open"]});
    prepare_factory_admit(
        "proposal-1",
        &proposal,
        "git/pr",
        Some("open a pr"),
        None,
        blobs.path(),
    )
    .unwrap()
    .command
}

fn read(path: &str) -> SkillsIn {
    SkillsIn::Read { path: path.into() }
}

fn search(query: &str) -> SkillsIn {
    SkillsIn::Search(SearchRequest {
        query: query.into(),
        ..Default::default()
    })
}

fn failure(call_seq: u64) -> SkillsIn {
    SkillsIn::RecordOutcome(Outcome {
        path: "git/pr".into(),
        revision: 1,
        episode: 1,
        call_seq,
        success: false,
        aborted: false,
        score_permille: -1000,
        duration_ms: 5,
        error_kind: Some("boom".into()),
        step: call_seq,
    })
}

pub enum Frame {
    Commands(Vec<Value>),
    /// Fires the most recently armed timer.
    Timer,
}

pub fn frames() -> Vec<Frame> {
    let commands = |c: &[SkillsIn]| Frame::Commands(c.iter().map(envelope).collect::<Vec<_>>());
    let notify = SkillsIn::NotifyCorpusUpdated {
        rev: "r2".into(),
        source_changed: true,
    };
    vec![
        // 0: corpus sync over the packaged base.
        commands(&[
            SkillsIn::BootSync { rev: "r1".into() },
            notify.clone(),
            notify,
            read("web/old"),
            read("web/keep"),
        ]),
        // 1: admission and the read path.
        commands(&[
            factory_put(),
            SkillsIn::Summary,
            search("pr"),
            read("git/pr"),
        ]),
        // 2: maintenance.
        Frame::Timer,
        // 3, 4: health transitions.
        commands(&[failure(1), failure(2), failure(3)]),
        commands(&[failure(4), failure(5), failure(6), read("git/pr")]),
        // 5: local override, then restore.
        commands(&[
            SkillsIn::PutSkill {
                record: record("local/web/keep", "my fetch"),
                expected_revision: None,
            },
            read("web/keep"),
            SkillsIn::DeprecateSkill {
                path: "local/web/keep".into(),
            },
            read("web/keep"),
            SkillsIn::Summary,
        ]),
        // 6: unusable rows are rejected without holding back the rows around them.
        Frame::Commands(vec![
            envelope(&SkillsIn::DeprecateSkill {
                path: "web/keep".into(),
            }),
            json!({"version":2,"command":"Summary"}),
            json!({"version":1,"command":"Nope"}),
            envelope(&SkillsIn::ImportPack {
                pack_id: "a/../b".into(),
                records: vec![],
            }),
            json!({"version":1,"command":"x".repeat(70 * 1024)}),
            envelope(&SkillsIn::Summary),
        ]),
    ]
}

pub struct Recorded {
    pub ok: bool,
    pub before: Files,
    pub files: Files,
    pub timers: Vec<(String, u64)>,
}

impl Recorded {
    pub fn replies(&self) -> Vec<Value> {
        let doc: Value = serde_json::from_slice(&self.files[REPLIES]).unwrap();
        doc["replies"].as_array().unwrap().clone()
    }
}

/// Runs the scenario; `step(files, events, step, logical_time_us)` executes one wake.
pub fn drive(mut step: impl FnMut(Files, &[Value], u64, u64) -> Outcome1) -> Vec<Recorded> {
    let mut files = initial_files();
    let mut next = 0;
    let mut armed: Option<(String, u64)> = None;
    let mut recorded = vec![];
    for (n, frame) in frames().into_iter().enumerate() {
        let n = n as u64;
        let mut time = (n + 1) * 1_000_000;
        let events = match frame {
            Frame::Commands(commands) => commands
                .into_iter()
                .map(|c| {
                    let wake = inbox_row(&mut files, next, c);
                    next += 1;
                    wake
                })
                .collect(),
            Frame::Timer => {
                let (id, at) = armed.take().expect("an armed timer");
                time = at;
                vec![
                    json!({"source":SOURCE,"seq":100 + n,"logical_time":at,"kind":"runtime.timer","payload":{"id":id,"at":at},"correlation_id":id}),
                ]
            }
        };
        let before = files.clone();
        let out = step(files, &events, n, time);
        files = out.files.clone();
        if let Some(t) = out.timers.last() {
            armed = Some(t.clone());
        }
        recorded.push(Recorded {
            ok: out.ok,
            before,
            files: out.files,
            timers: out.timers,
        });
    }
    recorded
}
