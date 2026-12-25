//! ADR-0059 option A: surface answer -> App -> Face, through surface-session
//! admission. The App is a native reference engine and, with `native-engine`, the
//! `coglets/grounding-app` Wasm guest. This test carries its reports to Face, so
//! it qualifies no surface control or return route.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use coglet_face::{
    grounding::{Answer, Grounding},
    projection::{CONFIG, SNAPSHOT},
    wake,
};
use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_runtime::{
    Engine, EngineReport, RuntimeService, StepHost, SurfaceBinding, SurfaceSession,
    TrustedExtensionCatalog, cbor, digest,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const APP: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ROUTER: &str = "hub:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SURFACE: &str = "surface:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const OTHER: &str = "surface:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const REQUEST: &str = "11111111111111111111111111111111";
const STATE: &str = "/data/slot.json";
const RAW: &[u8] = include_bytes!("../../../coglets/face/catalogs/grounding.catalog.v1.json");

fn catalog() -> TrustedExtensionCatalog {
    TrustedExtensionCatalog::from_pinned_bytes(RAW, &digest(RAW)).unwrap()
}

fn report(grounding: Value) -> Value {
    let status = if grounding["state"] == "grounded" {
        "working"
    } else {
        "needs_help"
    };
    json!({"mission":"delivery","intent":"deliver","status":status,
        "progress":{"done":0,"total":1,"unit":"items","phase":"ready"},
        "question":null,"grounding":grounding})
}

/// The App's four admission rules. State is its pending slot, or null.
fn resolves(state: &Value, event: &Value) -> Option<Answer> {
    let p = &event["payload"];
    let slot = &state["slot"];
    let value = &p["value"];
    let typed = match slot["expected_type"].as_str()? {
        "text" => value.is_string(),
        "integer" => value.as_i64().is_some(),
        "boolean" => value.is_boolean(),
        _ => false,
    };
    let candidates = slot["candidates"].as_array()?;
    let answer = Answer {
        slot_name: p["slot_name"].as_str()?.into(),
        value: value.clone(),
    };
    // `valid` is Face's own text rule, applied before the slot closes.
    let grounded = Grounding::Grounded {
        request: REQUEST.into(),
        answer: Some(answer.clone()),
    };
    (event["source"] == state["surface"]
        && p["request"] == state["request"]
        && p["slot_name"] == slot["slot_name"]
        && typed
        && (candidates.is_empty() || candidates.contains(value))
        && grounded.valid())
    .then_some(answer)
}

struct NativeApp {
    initial: Value,
}
impl Engine for NativeApp {
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
        let mut state = match host.files.files().get(STATE) {
            Some(raw) => serde_json::from_slice(&hex::decode(raw).unwrap()).unwrap(),
            None => self.initial.clone(),
        };
        for event in inputs["events"].as_array().unwrap() {
            let Some(answer) = resolves(&state, event) else {
                continue;
            };
            // With the answer, then without it, so a focus round trip cannot
            // leave Face waiting for a slot the App has already closed.
            let resolved = [
                json!({"state":"grounded","request":REQUEST,"answer":answer}),
                json!({"state":"grounded","request":REQUEST}),
            ];
            for (i, grounding) in resolved.into_iter().enumerate() {
                let action = json!({"id":format!("{:032x}", i + 1),"coglet":APP,
                    "capability":"grounding.report","args":report(grounding),
                    "deadline":50_000_000,"correlation_id":REQUEST});
                assert_eq!(host.import_value("emit", &action)?, 0);
            }
            state = Value::Null;
        }
        host.guest_write(STATE, &serde_json::to_vec(&state).unwrap())?;
        Ok(EngineReport {
            usage: json!({"compute":10,"memory_pages":1,"wall_time_us":20,"host_bytes":0}),
            failure: None,
        })
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Native,
    #[cfg(feature = "native-engine")]
    Wasm,
}
const KINDS: &[Kind] = &[
    Kind::Native,
    #[cfg(feature = "native-engine")]
    Kind::Wasm,
];

enum App {
    Native(NativeApp),
    #[cfg(feature = "native-engine")]
    Wasm(Box<coglet_runtime::NativeEngine>),
}
impl Engine for App {
    fn metadata(&self) -> Option<Value> {
        match self {
            Self::Native(app) => app.metadata(),
            #[cfg(feature = "native-engine")]
            Self::Wasm(app) => app.metadata(),
        }
    }
    fn admit(&mut self, inputs: &Value, host: &StepHost) -> Result<(), String> {
        match self {
            Self::Native(app) => app.admit(inputs, host),
            #[cfg(feature = "native-engine")]
            Self::Wasm(app) => app.admit(inputs, host),
        }
    }
    fn execute(&mut self, inputs: &Value, host: &mut StepHost) -> Result<EngineReport, String> {
        match self {
            Self::Native(app) => app.execute(inputs, host),
            #[cfg(feature = "native-engine")]
            Self::Wasm(app) => app.execute(inputs, host),
        }
    }
}

/// The guest as built for installation, with R3 float canonicalization.
#[cfg(feature = "native-engine")]
fn wasm() -> &'static [u8] {
    static WASM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    WASM.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join("target/grounding-app");
        let status = std::process::Command::new(env!("CARGO"))
            .args(["rustc", "--locked", "--release", "--lib"])
            .args(["--target", "wasm32-wasip1", "--manifest-path"])
            .arg(root.join("coglets/grounding-app/Cargo.toml"))
            .args(["--", "-C", "link-arg=--max-memory=16777216"])
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(status.success(), "grounding App guest build failed");
        let built = target.join("wasm32-wasip1/release/coglet_grounding_app.wasm");
        let raw = std::fs::read(built).unwrap();
        coglet_engine::nancanon::canonicalize(&raw).unwrap().0
    })
}

/// Install the guest and its pending slot through the ordinary setup files.
#[cfg(feature = "native-engine")]
fn install(setup: &mut Value, initial: &Value) -> App {
    let code = wasm();
    let files = &mut setup["initial_files"];
    files["/code/bin/step.wasm"] = json!(hex::encode(code));
    files[STATE] = json!(hex::encode(serde_json::to_vec(initial).unwrap()));
    let raw = hex::decode(files["/code/build/provenance.cbor"].as_str().unwrap()).unwrap();
    let mut provenance: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    provenance["rewritten_sha256"] = json!(digest(code));
    files["/code/build/provenance.cbor"] = json!(hex::encode(cbor(&provenance).unwrap()));
    let budgets = &setup["manifest"]["budgets"];
    let engine = coglet_runtime::NativeEngine::new(code.to_vec(), budgets, 8_388_608, 65_536);
    App::Wasm(Box::new(engine.unwrap()))
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let manifest = include_str!("../../../coglets/grounding-app/manifest.json");
    s["manifest"] = serde_json::from_str(manifest).unwrap();
    s["inputs"]["budgets"] = s["manifest"]["budgets"].clone();
    s["inputs"]["coglet"] = json!(APP);
    s["inputs"]["grants"] = json!(["grounding.report"]);
    s["inputs"]["events"] = json!([]);
    s
}

struct Rig {
    _dir: tempfile::TempDir,
    setup: Value,
    service: Arc<Mutex<RuntimeService>>,
    link: SurfaceSession,
    app: App,
    seq: u64,
}
impl Rig {
    fn new(kind: Kind, slot: &Value, pinned: &str, operations: &[&str], expires: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut setup = setup();
        let initial = json!({"surface":pinned,"request":REQUEST,"slot":slot});
        let app = match kind {
            Kind::Native => App::Native(NativeApp { initial }),
            #[cfg(feature = "native-engine")]
            Kind::Wasm => install(&mut setup, &initial),
        };
        let service = Arc::new(Mutex::new(
            RuntimeService::open_with_catalog(&dir.path().join("app.wal"), &setup, 128, catalog())
                .unwrap(),
        ));
        let binding = SurfaceBinding::new(SURFACE.into(), vec![APP.into()]).unwrap();
        let mut link = SurfaceSession::with_service(binding, service.clone()).unwrap();
        let entry = |name: &str, events: Value, actions: Value, schema: &str| {
            let uri = format!("https://softmax.com/schemas/grounding/v1#grounding-{schema}");
            json!({"name":name,"events":events,"reads":[],"actions":actions,
                "exclusive":[],"schemas":{name:uri}})
        };
        let answer = entry(
            "grounding.answer",
            json!(["grounding.answer"]),
            json!([]),
            "answer",
        );
        let reports = entry(
            "grounding.report",
            json!([]),
            json!(["grounding.report"]),
            "report",
        );
        for (kind, body) in [
            (
                "hello",
                json!({"surface":SURFACE,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":REQUEST}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":1001,"entries":[answer, reports],"correlation_id":REQUEST}),
            ),
            (
                "grants",
                json!({"epoch":1,"entries":[{"coglet":APP,"operations":operations,"resources":[],"expires":expires}],"correlation_id":REQUEST}),
            ),
        ] {
            let raw = cbor(&json!({"type":kind,"body":body})).unwrap();
            assert_eq!(link.send(&raw, 1002), 0, "{kind}");
        }
        while link.pop().is_some() {}
        Self {
            _dir: dir,
            setup,
            service,
            link,
            app,
            seq: 0,
        }
    }
    fn open(kind: Kind, slot: &Value) -> Self {
        Self::new(
            kind,
            slot,
            SURFACE,
            &["grounding.answer", "grounding.report"],
            100_000_000,
        )
    }
    fn send(&mut self, source: &str, payload: Value) -> i32 {
        self.seq += 1;
        let event = json!({"source":source,"kind":"grounding.answer","seq":self.seq,
            "logical_time":1100 + self.seq,"payload":payload,"correlation_id":REQUEST});
        let raw = cbor(&json!({"type":"event","body":event})).unwrap();
        self.link.send(&raw, 1100 + self.seq)
    }
    /// Run the App and return the reports the surface link was asked to carry.
    fn step(&mut self) -> Vec<Value> {
        let mut context = self.setup["inputs"].clone();
        context["logical_time"] = json!(1200 + self.seq);
        let record = self
            .service
            .lock()
            .unwrap()
            .run_next(&context, &mut self.app)
            .unwrap();
        // A trapped App must not pass as one that refused the answer.
        if let Some(record) = record {
            assert_eq!(record["journal"]["status"], "committed", "{record}");
        }
        // Each pump queues at most one committed action on the link.
        for _ in 0..2 {
            self.link.pump_dispatch(1200 + self.seq).unwrap();
        }
        std::iter::from_fn(|| self.link.pop())
            .filter_map(|raw| {
                let m: Value = coglet_types::decode("surface-message", &raw)
                    .unwrap()
                    .deserialized()
                    .unwrap();
                (m["type"] == "act").then(|| m["body"]["action"]["args"].clone())
            })
            .collect()
    }
    fn answer(&mut self, slot_name: &str, value: Value) -> Vec<Value> {
        let payload = json!({"request":REQUEST,"slot_name":slot_name,"value":value});
        assert_eq!(self.send(SURFACE, payload), 0);
        self.step()
    }
}

#[derive(Default)]
struct Face {
    files: BTreeMap<String, Vec<u8>>,
    chat: Vec<String>,
    seq: u64,
}
impl Host for Face {
    fn call(&mut self, op: Operation, bytes: &[u8]) -> i32 {
        assert_eq!(
            op,
            Operation::Emit,
            "no model, read, timer or execution call"
        );
        let a: Value = coglet_types::decode("action", bytes)
            .unwrap()
            .deserialized()
            .unwrap();
        if a["capability"] == "face.chat" {
            self.chat.push(a["args"]["text"].as_str().unwrap().into());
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
            let at = (offset as usize).min(b.len());
            b[at..at.saturating_add(limit).min(b.len())].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, bytes: &[u8]) -> Result<(), HostError> {
        self.files.insert(p.into(), bytes.into());
        Ok(())
    }
}
impl Face {
    fn new() -> Self {
        let mut face = Self::default();
        face.files.insert(
            CONFIG.into(),
            serde_json::to_vec(&json!({"mission_source":APP,"router_source":ROUTER,"speech_source":OTHER,"voice":"off"}))
                .unwrap(),
        );
        face
    }
    /// Deliver one event and return the chat lines it produced.
    fn deliver(&mut self, source: &str, kind: &str, payload: Value) -> Vec<String> {
        self.seq += 1;
        let event: Event =
            serde_json::from_value(json!({"source":source,"kind":kind,"seq":self.seq,
            "logical_time":1,"correlation_id":REQUEST,"payload":payload}))
            .unwrap();
        let at = self.chat.len();
        wake(&mut Context::new(self, self.seq, self.seq, 42), &[event]).unwrap();
        self.chat.split_off(at)
    }
    fn focus(&mut self, mission: &str) {
        let focus = json!({"mission":mission,"intent":"Deliver the package","audience":"user","request":REQUEST});
        self.deliver(ROUTER, "face.focus", focus);
    }
    fn report(&mut self, report: &Value) -> Vec<String> {
        self.deliver(APP, "intent.report", report.clone())
    }
    fn deck(&self) -> Value {
        serde_json::from_slice::<Value>(&self.files[SNAPSHOT]).unwrap()["deck"].clone()
    }
}

fn slot(kind: &str, candidates: Value) -> Value {
    json!({"slot_name":"destination","expected_type":kind,"required":true,"candidates":candidates})
}
fn pending(slot: &Value) -> Value {
    let state = if slot["candidates"] == json!([]) {
        "missing"
    } else {
        "ambiguous"
    };
    report(json!({"state":state,"request":REQUEST,"slot":slot}))
}
fn asked(slot: &Value) -> Face {
    let mut face = Face::new();
    face.focus("delivery");
    assert_eq!(face.report(&pending(slot)).len(), 1, "one prompt");
    face
}

#[test]
fn grounded_needs_no_clarification_turn() {
    let mut face = Face::new();
    face.focus("delivery");
    let chat = face.report(&report(json!({"state":"grounded","request":REQUEST})));
    assert_eq!(chat, ["Working on: Deliver the package."]);
}

#[test]
fn missing_and_ambiguous_slots_ask_once_and_resume_on_the_surface_answer() {
    for &kind in KINDS {
        for (slot, value) in [
            (slot("integer", json!([])), json!(i64::MIN)),
            (slot("boolean", json!([])), json!(false)),
            (slot("text", json!(["North", "South"])), json!("South")),
        ] {
            let mut face = asked(&slot);
            let mut app = Rig::open(kind, &slot);
            let reports = app.answer("destination", value.clone());
            assert_eq!(reports.len(), 2);
            assert_eq!(
                face.report(&reports[0]),
                ["Working on: Deliver the package."]
            );
            assert_eq!(face.deck()["grounding"]["answer"]["value"], value);
            assert!(face.report(&reports[1]).is_empty());
            assert!(face.deck()["grounding"].get("answer").is_none());
            assert!(
                app.answer("destination", value).is_empty(),
                "duplicate answer"
            );
        }
    }
}

#[test]
fn invalid_answers_leave_the_slot_open() {
    for &kind in KINDS {
        let text = slot("text", json!([]));
        let mut app = Rig::open(kind, &text);
        for value in [
            json!("10:30"),
            json!("notes.txt"),
            json!("a_b"),
            json!("North "),
            json!(""),
            json!(1),
        ] {
            assert!(
                app.answer("destination", value.clone()).is_empty(),
                "{value}"
            );
        }
        assert!(app.answer("other", json!("North")).is_empty(), "wrong slot");
        let stale = json!({"request":"2".repeat(32),"slot_name":"destination","value":"North"});
        assert_eq!(app.send(SURFACE, stale), 0);
        assert!(app.step().is_empty(), "wrong request");
        assert_eq!(app.answer("destination", json!("North")).len(), 2);

        let choice = slot("text", json!(["North", "South"]));
        let mut app = Rig::open(kind, &choice);
        assert!(app.answer("destination", json!("East")).is_empty());
        assert_eq!(app.answer("destination", json!("North")).len(), 2);
    }
}

#[test]
fn only_the_pinned_and_granted_surface_can_answer() {
    for &kind in KINDS {
        let text = slot("text", json!([]));
        let good = json!({"request":REQUEST,"slot_name":"destination","value":"North"});
        let both = ["grounding.answer", "grounding.report"];
        for (label, mut app, source) in [
            ("claimed source", Rig::open(kind, &text), OTHER),
            (
                "missing grant",
                Rig::new(kind, &text, SURFACE, &both[1..], 100_000_000),
                SURFACE,
            ),
            (
                "expired grant",
                Rig::new(kind, &text, SURFACE, &both, 1050),
                SURFACE,
            ),
        ] {
            assert_ne!(app.send(source, good.clone()), 0, "{label}");
            assert!(app.step().is_empty(), "{label}");
        }
        let mut app = Rig::new(kind, &text, OTHER, &both, 100_000_000);
        assert_eq!(app.send(SURFACE, good), 0);
        assert!(app.step().is_empty(), "App pins another surface");
    }
}

#[test]
fn after_a_focus_round_trip_the_report_without_the_answer_resolves() {
    for &kind in KINDS {
        let text = slot("text", json!([]));
        let mut face = asked(&text);
        let reports = Rig::open(kind, &text).answer("destination", json!("North"));
        face.focus("elsewhere");
        face.focus("delivery");
        let before = face.files[SNAPSHOT].clone();
        assert!(face.report(&reports[0]).is_empty());
        assert_eq!(face.files[SNAPSHOT], before, "report with answer rejected");
        assert_eq!(
            face.report(&reports[1]),
            ["Working on: Deliver the package."]
        );
    }
}

#[test]
fn catalog_fixtures() {
    for &kind in KINDS {
        // The pinned schema is the outer bound; the App applies the slot's rules.
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../coglets/face/catalogs/grounding.fixtures.json"
        ))
        .unwrap();
        for case in fixtures["valid"].as_array().unwrap() {
            let mut app = Rig::open(kind, &slot("text", json!([])));
            assert_eq!(app.send(SURFACE, case.clone()), 0, "{case}");
        }
        for case in fixtures["invalid"].as_array().unwrap() {
            let mut app = Rig::open(kind, &slot("text", json!([])));
            assert_ne!(app.send(SURFACE, case.clone()), 0, "{case}");
        }
    }
}
