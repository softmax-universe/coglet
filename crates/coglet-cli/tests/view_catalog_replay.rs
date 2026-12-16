use coglet_llm::sfmd_view::{Bridge, Kind, Operation, View, schema_pin};
use coglet_types::{Act, Read};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    process::{Command, Output},
};
use tempfile::TempDir;

const C: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const ID: &str = "11111111111111111111111111111111";
const SCHEMA: &str = "{\"type\":\"object\"}";
fn views(n: usize) -> Vec<View> {
    (0..n)
        .map(|i| View {
            name: format!("view{i}"),
            requires: Default::default(),
            operations: vec![Operation {
                name: format!("view{i}.read"),
                kind: Kind::Read,
                label: "local fixture".into(),
                schema: SCHEMA.as_bytes().to_vec(),
                requires: Default::default(),
            }],
        })
        .collect()
}
fn catalog(views: &[View]) -> Value {
    json!({"views": views.iter().map(|v| json!({"name":v.name,"requires":v.requires,
        "operations":v.operations.iter().map(|o| json!({"name":o.name,
            "kind":if o.kind == Kind::Read {"read"} else {"act"},"label":o.label,
            "schema":String::from_utf8(o.schema.clone()).unwrap(),"requires":o.requires})).collect::<Vec<_>>()
    })).collect::<Vec<_>>()})
}
struct Fixture {
    dir: TempDir,
    views: Vec<View>,
    caps: Value,
    grants: Value,
}
impl Fixture {
    fn new(views: Vec<View>) -> Self {
        let caps = json!({"revision":1,"clock":0,"correlation_id":ID,"entries":views.iter().map(|v|
            json!({"name":format!("{}.catalog",v.name),"events":[],"exclusive":[],
                "reads":v.operations.iter().filter(|o|o.kind==Kind::Read).map(|o|&o.name).collect::<Vec<_>>(),
                "actions":v.operations.iter().filter(|o|o.kind==Kind::Act).map(|o|&o.name).collect::<Vec<_>>(),
                "schemas":v.operations.iter().map(|o|(o.name.clone(),schema_pin(&o.schema))).collect::<BTreeMap<_,_>>()})
        ).collect::<Vec<_>>()});
        let grants = json!({"epoch":1,"correlation_id":ID,"entries":[{"coglet":C,"expires":100,
            "resources":[],"operations":views.iter().flat_map(|v|v.operations.iter().map(|o|&o.name)).collect::<Vec<_>>() }]});
        let f = Self {
            dir: tempfile::tempdir().unwrap(),
            views,
            caps,
            grants,
        };
        f.save();
        f
    }
    fn save(&self) {
        for (name, value) in [
            ("catalog", catalog(&self.views)),
            ("caps", self.caps.clone()),
            ("grants", self.grants.clone()),
        ] {
            fs::write(
                self.dir.path().join(name),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
    }
    fn pin(&self) -> String {
        schema_pin(&Bridge::document(&self.views).unwrap())
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_coglet"))
            .arg("view-catalog")
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }
    fn replay(&self, recording: &Value, pin: &str, now: &str) -> Output {
        fs::write(
            self.dir.path().join("recording"),
            serde_json::to_vec(recording).unwrap(),
        )
        .unwrap();
        self.run(&[
            "replay",
            "--catalog",
            "catalog",
            "--recording",
            "recording",
            "--expected-pin",
            pin,
            "--capabilities",
            "caps",
            "--grants",
            "grants",
            "--coglet",
            C,
            "--epoch",
            "1",
            "--logical-time",
            now,
        ])
    }
}
fn value(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn refused(out: Output) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "partial output");
}
fn fixture() -> Fixture {
    let mut vs = views(2);
    vs[1].requires.insert("view0.prepare".into());
    vs[0].operations.push(Operation {
        name: "view0.prepare".into(),
        kind: Kind::Act,
        label: "prepare".into(),
        schema: SCHEMA.as_bytes().to_vec(),
        requires: Default::default(),
    });
    Fixture::new(vs)
}
fn read(name: &str) -> String {
    let r: Read = serde_json::from_value(json!({"coglet":C,"capability":name,"args":{},
        "grant_epoch":1,"deadline":200,"correlation_id":ID}))
    .unwrap();
    hex::encode(r.to_cbor().unwrap())
}
fn act() -> String {
    let a: Act = serde_json::from_value(json!({"grant_epoch":1,"action":{"id":ID,"coglet":C,
        "capability":"view0.prepare","args":{},"deadline":200,"correlation_id":ID}}))
    .unwrap();
    hex::encode(a.to_cbor().unwrap())
}
// Preserve numeric CBOR values under workspace serde_json/arbitrary_precision
// feature unification; generic JSON serialization exposes private number maps.
fn typed_bytes(rule: &str, v: &Value) -> Vec<u8> {
    fn cbor(v: &Value) -> coglet_types::Value {
        use coglet_types::Value as Cbor;
        match v {
            Value::Null => Cbor::Null,
            Value::Bool(b) => Cbor::Bool(*b),
            Value::String(s) => Cbor::Text(s.clone()),
            Value::Number(n) => Cbor::Integer(if let Some(u) = n.as_u64() {
                u.into()
            } else {
                n.as_i64().unwrap().into()
            }),
            Value::Array(a) => Cbor::Array(a.iter().map(cbor).collect()),
            Value::Object(m) => Cbor::Map(
                m.iter()
                    .map(|(k, v)| (Cbor::Text(k.clone()), cbor(v)))
                    .collect(),
            ),
        }
    }
    coglet_types::encode_typed(rule, &cbor(v)).unwrap()
}
fn reply(request: &str, kind: &str, status: &str) -> Value {
    let (rule, v) = if kind == "act" {
        (
            "action-outcome",
            if status == "succeeded" {
                json!({"id":ID,"correlation_id":ID,"status":status,"result":{}})
            } else {
                json!({"id":ID,"correlation_id":ID,"status":status,"error":{
                    "code":"unavailable","message":"recorded failure","retryable":false}})
            },
        )
    } else {
        (
            "read-reply",
            json!({"correlation_id":ID,"ok":true,"snapshot":1,"value":{}}),
        )
    };
    json!({"kind":kind,"request":request,"response":hex::encode(typed_bytes(rule, &v))})
}
fn session(status: &str) -> Value {
    let r0 = read("view0.read");
    let r1 = read("view1.read");
    let a = act();
    json!({"steps":[{"kind":"open","view":"view0","request":r0},
        {"kind":"act","request":a},{"kind":"index","page":0},
        {"kind":"open","view":"view1","request":r1}],
        "responses":[reply(&r0,"read",""),reply(&a,"act",status),reply(&r1,"read","")]})
}
#[test]
fn recorded_view_session_replay_is_byte_deterministic() {
    let f = fixture();
    let s = session("succeeded");
    let a = f.replay(&s, &f.pin(), "10");
    let b = f.replay(&s, &f.pin(), "10");
    assert_eq!(a.stdout, b.stdout);
    let v = value(a);
    assert_eq!(v["offline"], true);
    assert!(!v["index"].as_str().unwrap().contains("view1"));
    assert!(
        v["steps"][2]["result"]["index"]
            .as_str()
            .unwrap()
            .contains("view1")
    );
    assert!(
        v["steps"][3]["result"]["view"]
            .as_str()
            .unwrap()
            .starts_with("# view1")
    );
    for step in v["steps"].as_array().unwrap() {
        assert_eq!(step["accepted"], true);
    }
}
#[test]
fn failed_recorded_action_never_unlocks_view() {
    let f = fixture();
    let mut s = session("failed");
    s["responses"].as_array_mut().unwrap().pop();
    let v = value(f.replay(&s, &f.pin(), "10"));
    assert_eq!(v["steps"][3]["accepted"], false);
    assert!(
        !v["steps"][2]["result"]["index"]
            .as_str()
            .unwrap()
            .contains("view1")
    );
    // A refused attempt followed by a successful action can still unlock it.
    let mut s = session("succeeded");
    s["steps"].as_array_mut().unwrap().insert(
        0,
        json!({"kind":"open","view":"view1","request":read("view1.read")}),
    );
    let v = value(f.replay(&s, &f.pin(), "10"));
    assert_eq!(v["steps"][0]["accepted"], false);
    assert_eq!(v["steps"][4]["accepted"], true);
}
#[test]
fn replay_rechecks_expired_grants_and_pins() {
    let mut f = fixture();
    let s = session("succeeded");
    refused(f.replay(&s, "sha256:wrong", "10"));
    refused(f.replay(&s, &f.pin(), "100")); // historical replies now extra
    let mut no_replies = s.clone();
    no_replies["responses"] = json!([]);
    let v = value(f.replay(&no_replies, &f.pin(), "100"));
    assert_eq!(v["steps"][1]["accepted"], false);
    f.caps["entries"][0]["schemas"]["view0.prepare"] = json!("sha256:wrong");
    f.save();
    refused(f.replay(&s, &f.pin(), "10"));
    let mut s = s;
    s["responses"].as_array_mut().unwrap().truncate(1);
    let v = value(f.replay(&s, &f.pin(), "10"));
    assert_eq!(v["steps"][1]["accepted"], false);
    assert_eq!(v["steps"][3]["accepted"], false);
}
#[test]
fn replay_rejects_extra_missing_or_reordered_responses() {
    let f = fixture();
    for mode in 0..6 {
        let mut s = session("succeeded");
        let rs = s["responses"].as_array_mut().unwrap();
        match mode {
            0 => {
                rs.pop();
            }
            1 => rs.push(rs[0].clone()),
            2 => rs.swap(0, 1),
            3 => rs[0]["request"] = json!(read("view1.read")),
            4 => rs[1]["response"] = rs[0]["response"].clone(),
            _ => rs[2]["response"] = json!("ff"),
        }
        refused(f.replay(&s, &f.pin(), "10"));
    }
}
#[test]
fn malformed_tail_emits_no_partial_report() {
    let f = fixture();
    let s = session("succeeded");
    for name in ["catalog", "caps", "grants"] {
        f.save();
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(f.dir.path().join(name))
            .unwrap()
            .write_all(b" junk")
            .unwrap();
        refused(f.replay(&s, &f.pin(), "10"));
    }
    f.save();
    let mut s = s;
    s["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"act","request":"zz"}));
    refused(f.replay(&s, &f.pin(), "10"));
    // recording syntax tail (run directly so replay helper cannot overwrite it)
    f.replay(&session("succeeded"), &f.pin(), "10");
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(f.dir.path().join("recording"))
        .unwrap()
        .write_all(b" junk")
        .unwrap();
    refused(f.run(&[
        "replay",
        "--catalog",
        "catalog",
        "--recording",
        "recording",
        "--expected-pin",
        &f.pin(),
        "--capabilities",
        "caps",
        "--grants",
        "grants",
        "--coglet",
        C,
        "--epoch",
        "1",
        "--logical-time",
        "10",
    ]));
}
#[test]
fn replay_enforces_total_byte_and_step_limits() {
    let f = fixture();
    let s = json!({"steps":vec![json!({"kind":"index","page":0});128],"responses":[]});
    assert_eq!(
        value(f.replay(&s, &f.pin(), "10"))["steps"]
            .as_array()
            .unwrap()
            .len(),
        128
    );
    let mut s = s;
    s["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"index","page":0}));
    refused(f.replay(&s, &f.pin(), "10"));
    let mut s = session("succeeded");
    s["responses"][2]["response"] = json!("00".repeat(4097));
    refused(f.replay(&s, &f.pin(), "10"));
    s["responses"][2]["response"] = json!("00".repeat(1024 * 1024));
    refused(f.replay(&s, &f.pin(), "10"));
    let mut s = session("succeeded");
    s["responses"] = json!(vec![s["responses"][0].clone(); 129]);
    refused(f.replay(&s, &f.pin(), "10"));
}
#[test]
fn replay_performs_no_external_io_and_preserves_inputs() {
    let mut f = fixture();
    f.views[0].operations[0].schema = b"https://127.0.0.1:1/never-fetch".to_vec();
    f.views[0].operations[0].label = "$(touch marker)".into();
    f.caps["entries"][0]["schemas"]["view0.read"] =
        json!(schema_pin(&f.views[0].operations[0].schema));
    f.save();
    let before: Vec<_> = ["catalog", "caps", "grants"]
        .map(|p| fs::read(f.dir.path().join(p)).unwrap())
        .into();
    value(f.replay(&session("succeeded"), &f.pin(), "10"));
    let after: Vec<_> = ["catalog", "caps", "grants"]
        .map(|p| fs::read(f.dir.path().join(p)).unwrap())
        .into();
    assert_eq!(before, after);
    assert_eq!(fs::read_dir(f.dir.path()).unwrap().count(), 4);
    let source = include_str!("../src/view_catalog_replay.rs");
    for forbidden in [
        "reqwest",
        "std::process",
        "TcpStream",
        "SystemTime",
        "Command::",
    ] {
        assert!(!source.contains(forbidden));
    }
}
#[test]
fn read_refusal_and_invalid_response_bindings_are_not_facts() {
    let f = fixture();
    let mut s = session("succeeded");
    s["responses"][0]["response"] = json!(hex::encode(typed_bytes(
        "read-reply",
        &json!({"correlation_id":ID,"ok":false,"error":{"code":"unavailable","message":"no snapshot","retryable":false}})
    )));
    let v = value(f.replay(&s, &f.pin(), "10"));
    assert_eq!(v["steps"][0]["accepted"], false);
    assert_eq!(v["steps"][3]["accepted"], true);
    for rule in ["read-reply", "action-outcome"] {
        let mut s = session("succeeded");
        let mut v: Value = coglet_types::decode_typed(
            rule,
            &hex::decode(
                s["responses"][if rule == "read-reply" { 0 } else { 1 }]["response"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        v["correlation_id"] = json!("22222222222222222222222222222222");
        s["responses"][if rule == "read-reply" { 0 } else { 1 }]["response"] =
            json!(hex::encode(typed_bytes(rule, &v)));
        refused(f.replay(&s, &f.pin(), "10"));
    }
    // Epoch, identity, deadline and readiness are rechecked, not tape authority.
    for (field, replacement) in [
        ("grant_epoch", json!(2)),
        ("deadline", json!(10)),
        (
            "coglet",
            json!("coglet:2222222222222222222222222222222222222222222222222222222222222222"),
        ),
    ] {
        let mut s = session("succeeded");
        let mut r: Value =
            coglet_types::decode_typed("read", &hex::decode(read("view0.read")).unwrap()).unwrap();
        r[field] = replacement;
        s["steps"][0]["request"] = json!(hex::encode(typed_bytes("read", &r)));
        s["responses"].as_array_mut().unwrap().remove(0);
        assert_eq!(
            value(f.replay(&s, &f.pin(), "10"))["steps"][0]["accepted"],
            false
        );
    }
}
