//! Runtime negotiated wire-minor selection and 0.2->0.1 downgrade fences.
//!
//! The pinned product catalog here is a SYNTHETIC CLOSED fixture (`softmax` names
//! used only because they exercise the three-component grammar). It is not the
//! app catalog, app delivery, or a Rust/Swift conformance adapter registration.
//! In-process sessions drive the same byte API as the C `send/recv`; the daemon
//! test below drives the real production Unix-socket transport.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use coglet_runtime::{
    ContractProfile, DurableStore, RuntimeService, SurfaceBinding, SurfaceSession,
    TrustedExtensionCatalog, cbor, digest,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const C: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const S: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FACE: &str = "4444444444444444444444444444444a";
const APP: &str = "6666666666666666666666666666666a";
const READ: &str = "8888888888888888888888888888888a";
const GAME: &[u8] = include_bytes!("../../examples/trusted-extension-catalog.json");

fn app_catalog() -> Vec<u8> {
    let uri = |n: &str| format!("https://example.invalid/softmax/1#{n}");
    let int = json!({"op":"range","min":0,"max":1_000_000});
    let text = json!({"op":"primitive","name":"tstr"});
    let field = |n: &str, t: &Value| json!({"name":n,"optional":false,"type":t});
    serde_json::to_vec(&json!({"version":1,"namespace":"softmax",
        "entries":{"softmax.app":["softmax.app_control"],"softmax.app_spare":[]},
        "schemas":{uri("empty"):"empty",uri("view"):"view",uri("nav"):"nav",uri("state"):"state"},
        "rules":{
            "empty":{"op":"record","fields":[]},
            "view":{"op":"record","fields":[field("revision",&int),field("window",&text),field("route",&text)]},
            "nav":{"op":"record","fields":[field("window",&text),field("route",&text)]},
            "state":{"op":"record","fields":[field("revision",&int)]}},
        "operations":{
            "softmax.app.state":{"entry":"softmax.app","direction":"read","input":uri("empty"),"output":uri("state"),"resources":[],"single_owner":true},
            "softmax.app.view_changed":{"entry":"softmax.app","direction":"event","input":uri("view"),"resources":[],"single_owner":true},
            "softmax.app.navigate":{"entry":"softmax.app","direction":"action","input":uri("nav"),"output":uri("empty"),"resources":["softmax.app_control"],"single_owner":true}}}))
    .unwrap()
}
fn catalog(raw: &[u8], profile: ContractProfile) -> TrustedExtensionCatalog {
    TrustedExtensionCatalog::from_pinned_bytes_with_profile(raw, &digest(raw), profile).unwrap()
}
fn setup(profile: ContractProfile, subs: &[&str], actions: &[Value]) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(C);
    s["manifest"]["subscriptions"] = json!(subs);
    if profile == ContractProfile::Surface02 {
        s["contract_profile"] = json!("surface-0.2");
    }
    s["initial_actions"] = json!(actions);
    s["initial_effect_ids"]["actions"] =
        json!(actions.iter().map(|a| a["id"].clone()).collect::<Vec<_>>());
    s
}
fn face_action() -> Value {
    json!({"coglet":C,"id":FACE,"capability":"expression.set_expression","args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":50_000_000,"correlation_id":"5".repeat(32)})
}
fn app_action() -> Value {
    json!({"coglet":C,"id":APP,"capability":"softmax.app.navigate","args":{"window":"main","route":"home"},"deadline":50_000_000,"correlation_id":"7".repeat(32)})
}
fn app_setup() -> Value {
    let mut s = setup(
        ContractProfile::Surface02,
        &["softmax.app.view_changed", "speech.start"],
        &[face_action(), app_action()],
    );
    s["supervisor_reads"] = json!([{"surface":S,"coglet":C,"operation":"softmax.app.state","args":{},"correlation_id":READ,"timeout_us":1_000_000}]);
    s
}
fn binding() -> SurfaceBinding {
    SurfaceBinding::new(S.into(), vec![C.into()]).unwrap()
}
fn dec(raw: &[u8]) -> Value {
    // 0.2 is the superset decoder for inspection; assertions on 0.1 validity are explicit.
    coglet_types::decode(ContractProfile::Surface02.rule("surface-message"), raw)
        .unwrap()
        .deserialized()
        .unwrap()
}
fn frozen_valid(raw: &[u8]) -> bool {
    coglet_types::decode("surface-message", raw).is_ok()
}
fn caps_for(entries: Value) -> Value {
    json!({"revision":1,"clock":1100,"entries":entries,"correlation_id":"2".repeat(32)})
}
fn face_entry() -> Value {
    json!({"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}})
}
fn speech_entry() -> Value {
    json!({"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"}})
}
fn app_entry() -> Value {
    let uri = |n: &str| format!("https://example.invalid/softmax/1#{n}");
    json!({"name":"softmax.app","events":["softmax.app.view_changed"],"reads":["softmax.app.state"],"actions":["softmax.app.navigate"],"exclusive":["softmax.app_control"],
        "schemas":{"softmax.app.view_changed":uri("view"),"softmax.app.state":uri("state"),"softmax.app.navigate":uri("nav")}})
}
fn grants(epoch: u64, ops: &[&str], resources: &[&str]) -> Value {
    json!({"epoch":epoch,"entries":[{"coglet":C,"operations":ops,"resources":resources,"expires":100_000_000}],"correlation_id":"3".repeat(32)})
}
const FACE_SPEECH: &[&str] = &["expression.set_expression", "speech.start"];
const FACE_SPEECH_RES: &[&str] = &["display.face", "audio.mic", "audio.speaker"];
fn all_app_grants(epoch: u64) -> Value {
    grants(
        epoch,
        &[
            "expression.set_expression",
            "speech.start",
            "softmax.app.state",
            "softmax.app.view_changed",
            "softmax.app.navigate",
        ],
        &[
            "display.face",
            "audio.mic",
            "audio.speaker",
            "softmax.app_control",
        ],
    )
}
/// Each refusal needs a never-used epoch, or it would pass for the wrong reason.
fn epoch() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(100);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}
fn view_event(seq: u64, extra: Option<(&str, Value)>) -> Value {
    let mut payload = json!({"revision":1,"window":"main","route":"home"});
    if let Some((k, v)) = extra {
        payload[k] = v;
    }
    json!({"source":S,"kind":"softmax.app.view_changed","seq":seq,"logical_time":1200+seq,"payload":payload,"correlation_id":"9".repeat(32)})
}
fn speech_event(seq: u64) -> Value {
    json!({"source":S,"kind":"speech.start","seq":seq,"logical_time":1200+seq,"payload":{"utterance":format!("{seq:x}").repeat(32),"position_ms":0},"correlation_id":"c".repeat(32)})
}

struct Peer {
    s: SurfaceSession,
    now: u64,
}
impl Peer {
    fn new(s: SurfaceSession, now: u64) -> Self {
        Self { s, now }
    }
    fn send(&mut self, kind: &str, body: Value) -> i32 {
        self.now += 1;
        let raw = cbor(&json!({"type":kind,"body":body})).unwrap();
        self.s.send(&raw, self.now)
    }
    fn raw_out(&mut self) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| self.s.pop()).collect()
    }
    fn out(&mut self) -> Vec<Value> {
        self.raw_out().iter().map(|r| dec(r)).collect()
    }
    fn hello(&mut self, versions: Value) -> Value {
        let body = json!({"surface":S,"offer":{"versions":versions},"clock":1000,"correlation_id":"1".repeat(32)});
        assert_eq!(self.send("hello", body), 0);
        let out = self.out();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["type"], "hello_reply");
        out[0]["body"]["selection"]["version"].clone()
    }
    fn ready(&mut self, version: &str, entries: Value, grant: Value) {
        let offer = if version == "0.1" {
            json!(["0.1"])
        } else {
            json!(["0.1", "0.2"])
        };
        assert_eq!(self.hello(offer), version);
        assert_eq!(self.send("capabilities", caps_for(entries)), 0);
        assert_eq!(self.send("grants", grant), 0);
    }
    fn pump(&mut self) -> Vec<Vec<u8>> {
        self.now += 1;
        self.s.pump_dispatch(self.now).unwrap();
        self.raw_out()
    }
}
struct Env {
    dir: tempfile::TempDir,
}
impl Env {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn wal(&self) -> PathBuf {
        self.dir.path().join("state.wal")
    }
    fn open(
        &self,
        setup: &Value,
        raw: Option<&[u8]>,
        profile: ContractProfile,
    ) -> Arc<Mutex<RuntimeService>> {
        Arc::new(Mutex::new(match raw {
            Some(raw) => {
                RuntimeService::open_with_catalog(&self.wal(), setup, 128, catalog(raw, profile))
                    .unwrap()
            }
            None => RuntimeService::open(&self.wal(), setup, 128).unwrap(),
        }))
    }
    fn state(&self) -> Value {
        let copy = self.dir.path().join("snapshot.wal");
        std::fs::copy(self.wal(), &copy).unwrap();
        DurableStore::open(&copy).unwrap().state().unwrap().clone()
    }
}
fn ready_app(env: &Env, raw: &[u8]) -> (Arc<Mutex<RuntimeService>>, Peer) {
    let service = env.open(&app_setup(), Some(raw), ContractProfile::Surface02);
    let mut p = session(&service, 0);
    p.ready(
        "0.2",
        json!([face_entry(), speech_entry(), app_entry()]),
        all_app_grants(1),
    );
    (service, p)
}

fn session(service: &Arc<Mutex<RuntimeService>>, now: u64) -> Peer {
    Peer::new(
        SurfaceSession::with_service(binding(), service.clone()).unwrap(),
        now,
    )
}

// Included behavior groups retain fully qualified test names and share fixtures.
include!("surface_wire_profile/negotiation.rs");
include!("surface_wire_profile/downgrade.rs");
include!("surface_wire_profile/daemon.rs");
include!("surface_wire_profile/native.rs");
include!("surface_wire_profile/adapter.rs");
