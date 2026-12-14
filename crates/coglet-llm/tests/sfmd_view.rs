use coglet_llm::sfmd_view::*;
use coglet_runtime::{Engine, EngineReport, MockEngine, Runtime, StepHost};
use coglet_types::{Act, Capabilities, Read};
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::BTreeMap;

const C: &str = "coglet:1111111111111111111111111111111111111111111111111111111111111111";
const ID: &str = "11111111111111111111111111111111";

fn operation(name: &str, kind: Kind, requires: &[&str]) -> Operation {
    Operation {
        name: name.into(),
        kind,
        label: "typed local fixture operation".into(),
        schema: br#"{"type":"object","additionalProperties":false}"#.to_vec(),
        requires: requirements(requires),
    }
}
fn catalog(tools: usize) -> Vec<View> {
    let mut views = vec![
        View {
            name: "editor".into(),
            requires: requirements(&[]),
            // Downstream action first models a deterministic first-affordance selector.
            operations: vec![
                operation("editor.publish", Kind::Act, &["editor.prepare"]),
                operation("editor.prepare", Kind::Act, &[]),
                operation("editor.read", Kind::Read, &[]),
            ],
        },
        View {
            name: "receipt".into(),
            requires: requirements(&["editor.publish"]),
            operations: vec![operation("receipt.read", Kind::Read, &[])],
        },
    ];
    for n in 0..tools {
        views.push(View {
            name: format!("tool{n}"),
            requires: requirements(&[]),
            operations: vec![
                operation(&format!("tool{n}.read"), Kind::Read, &[]),
                operation(&format!("tool{n}.update"), Kind::Act, &[]),
            ],
        });
    }
    views
}
fn bridge(views: &[View]) -> Bridge {
    Bridge::new(
        views.to_vec(),
        &schema_pin(&Bridge::document(views).unwrap()),
    )
    .unwrap()
}
fn caps(views: &[View]) -> Capabilities {
    serde_json::from_value(json!({"revision":1,"clock":0,"correlation_id":ID,
        "entries": views.iter().map(|v| json!({"name":format!("{}.catalog",v.name),"events":[],"exclusive":[],
            "reads":v.operations.iter().filter(|o|o.kind==Kind::Read).map(|o|&o.name).collect::<Vec<_>>(),
            "actions":v.operations.iter().filter(|o|o.kind==Kind::Act).map(|o|&o.name).collect::<Vec<_>>(),
            "schemas":v.operations.iter().map(|o|(o.name.clone(),schema_pin(&o.schema))).collect::<BTreeMap<_,_>>()
        })).collect::<Vec<_>>() })).unwrap()
}
fn grants(caps: &Capabilities) -> coglet_types::Grants {
    serde_json::from_value(json!({"epoch":1,"correlation_id":ID,"entries":[{
        "coglet":C,"expires":1000,"resources":[],"operations":caps.entries.iter()
            .flat_map(|e|e.reads.iter().chain(&e.actions)).collect::<Vec<_>>() }]}))
    .unwrap()
}
fn read(name: &str) -> Read {
    serde_json::from_value(json!({"coglet":C,"capability":name,"args":{},
        "grant_epoch":1,"deadline":100,"correlation_id":ID}))
    .unwrap()
}
fn act(name: &str) -> Act {
    serde_json::from_value(json!({"grant_epoch":1,"action":{"id":hex::encode(&sha2::Sha256::digest(name.as_bytes())[..16]),"coglet":C,
        "capability":name,"args":{},"deadline":100,"correlation_id":ID}}))
    .unwrap()
}

#[derive(Default)]
struct LocalAdapter {
    calls: Vec<Vec<u8>>,
    fail: bool,
}
impl AdapterApi for LocalAdapter {
    fn observe(&mut self, read: &Read) -> Result<Vec<u8>> {
        assert!(read.args.is_empty(), "fixture schema disallows extra args");
        self.calls.push(read.to_cbor()?);
        Ok(b"snapshot: local fixture".to_vec())
    }
    fn act(&mut self, act: &Act) -> Result<Vec<u8>> {
        if !act.action.args.is_empty() {
            return Err("fixture schema".into());
        }
        self.calls.push(act.to_cbor()?);
        if self.fail {
            return Err("adapter rejected".into());
        }
        coglet_types::encode_typed(
            "action-outcome",
            &json!({"id":act.action.id,
            "correlation_id":act.action.correlation_id,"status":"succeeded","result":{}}),
        )
    }
}

// Fixed selector sees only rendered affordances, not the prerequisite oracle.
fn first_action(text: &str) -> &str {
    text.lines()
        .find_map(|l| l.strip_prefix("- /act "))
        .unwrap()
        .split(':')
        .next()
        .unwrap()
}

#[derive(Clone, Default)]
struct Tape {
    entries: Vec<(Vec<u8>, Vec<u8>)>,
    cursor: Option<usize>,
}
impl Tape {
    fn call(
        &mut self,
        request: Vec<u8>,
        reply: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        if let Some(cursor) = self.cursor {
            let (expected, response) = self.entries.get(cursor).ok_or("missing tape reply")?;
            if expected != &request {
                return Err("replay request mismatch".into());
            }
            self.cursor = Some(cursor + 1);
            Ok(response.clone())
        } else {
            let response = reply()?;
            self.entries.push((request, response.clone()));
            Ok(response)
        }
    }
}
impl AdapterApi for Tape {
    fn observe(&mut self, read: &Read) -> Result<Vec<u8>> {
        self.call(read.to_cbor()?, || LocalAdapter::default().observe(read))
    }
    fn act(&mut self, act: &Act) -> Result<Vec<u8>> {
        self.call(act.to_cbor()?, || LocalAdapter::default().act(act))
    }
}
fn episode(staged: bool, tools: usize) -> (Metrics, Vec<u8>) {
    episode_with(staged, tools, &mut Tape::default())
}
fn episode_with(staged: bool, tools: usize, api: &mut Tape) -> (Metrics, Vec<u8>) {
    let views = catalog(tools);
    let mut b = bridge(&views);
    let caps = caps(&views);
    let grants = grants(&caps);
    let resident = if staged {
        b.root().to_owned()
    } else {
        b.flat().unwrap()
    };
    let mut metrics = Metrics::new(&resident);
    let mut recording = Vec::new();
    let mut navigation = ("editor".to_owned(), "editor.read".to_owned());
    if staged {
        let index = b.index(0, &caps, &grants, C, 1, 1).unwrap();
        let entry = index
            .lines()
            .find_map(|l| l.strip_prefix("- /open "))
            .unwrap();
        let (view, operation) = entry.split_once(" via ").unwrap();
        navigation = (view.to_owned(), operation.to_owned());
        assert_eq!(navigation.0, "editor");
        assert!(!index.contains("receipt"));
        metrics.episode_tokens += estimated_tokens(&resident)
            + estimated_tokens("/open index:0")
            + estimated_tokens(&index);
        recording.extend_from_slice(index.as_bytes());
    }
    // Two goals, with an explicit recovery turn for a premature action. Same
    // task oracle, catalog, adapter, estimator and downstream effects in both arms.
    for goal in ["editor.prepare", "editor.publish"] {
        let (view, snapshot) = b
            .open(
                &navigation.0,
                &read(&navigation.1),
                &caps,
                &grants,
                C,
                1,
                api,
            )
            .unwrap();
        let prompt = if staged {
            format!("{}{}", resident, view)
        } else {
            resident.clone()
        };
        let chosen = first_action(&prompt);
        let outcome = b.act(&act(chosen), &caps, &grants, C, 1, api);
        let response = match &outcome {
            Ok(v) => hex::encode(v),
            Err(e) => e.clone(),
        };
        metrics.turn(
            &prompt,
            chosen,
            &format!("{}{}", String::from_utf8_lossy(&snapshot), response),
            chosen == goal,
        );
        recording.extend_from_slice(prompt.as_bytes());
        recording.extend_from_slice(response.as_bytes());
        if chosen != goal {
            assert!(
                outcome.is_err(),
                "premature downstream effect must be refused"
            );
            let result = b.act(&act(goal), &caps, &grants, C, 1, api).unwrap();
            let response = hex::encode(result);
            metrics.turn(&prompt, goal, &response, true);
            recording.extend_from_slice(response.as_bytes());
        } else {
            outcome.unwrap();
        }
    }
    let (receipt, snapshot) = b
        .open("receipt", &read("receipt.read"), &caps, &grants, C, 1, api)
        .unwrap();
    metrics.episode_tokens += estimated_tokens(&resident)
        + estimated_tokens("/open receipt")
        + estimated_tokens(&receipt)
        + estimated_tokens(&String::from_utf8_lossy(&snapshot));
    recording.extend_from_slice(receipt.as_bytes());
    for (request, response) in &api.entries {
        recording.extend_from_slice(request);
        recording.extend_from_slice(response);
    }
    (metrics, recording)
}

#[test]
fn sfmd_staging_token_savings() {
    let (flat, flat_bytes) = episode(false, 24);
    let (staged, staged_bytes) = episode(true, 24);
    assert_eq!(episode(false, 24), (flat, flat_bytes));
    let (flat, _) = episode(false, 24);
    assert_eq!(episode(true, 24), (staged, staged_bytes));
    let (staged, _) = episode(true, 24);
    assert_eq!(bridge(&catalog(1)).root(), bridge(&catalog(24)).root());
    assert!(staged.resident_tokens < flat.resident_tokens);
    assert!(staged.episode_tokens < flat.episode_tokens);
    assert_eq!((staged.wrong_actions, staged.attempts), (0, 2));
    assert_eq!((flat.wrong_actions, flat.attempts), (1, 3));
    println!(
        "byte/4 proxy; fixed first-affordance selector, NOT model accuracy: flat={flat:?} rate={} staged={staged:?} rate={}",
        flat.wrong_action_rate(),
        staged.wrong_action_rate()
    );
}

#[test]
fn sfmd_bridge_rejects_ungranted() {
    let views = catalog(1);
    let mut b = bridge(&views);
    let caps = caps(&views);
    let grants = grants(&caps);
    let mut api = LocalAdapter::default();
    let request = act("editor.prepare");
    let mut deny = grants.clone();
    deny.entries.clear();
    assert!(b.act(&request, &caps, &deny, C, 1, &mut api).is_err());
    let mut stale = request.clone();
    stale.grant_epoch = 2;
    assert!(b.act(&stale, &caps, &grants, C, 1, &mut api).is_err());
    assert!(b.act(&request, &caps, &grants, C, 1000, &mut api).is_err());
    let other = format!("coglet:{}", "2".repeat(64));
    assert!(
        b.act(&request, &caps, &grants, &other, 1, &mut api)
            .is_err()
    );
    let mut expired = grants.clone();
    expired.entries[0].expires = 1;
    assert!(b.act(&request, &caps, &expired, C, 1, &mut api).is_err());
    let mut bad_pin = caps.clone();
    bad_pin.entries[0].schemas.insert(
        "editor.prepare".into(),
        coglet_types::Value::Text(schema_pin(b"changed")),
    );
    assert!(b.act(&request, &bad_pin, &grants, C, 1, &mut api).is_err());
    let mut removed = caps.clone();
    removed.entries[0].actions.clear();
    assert!(b.act(&request, &removed, &grants, C, 1, &mut api).is_err());
    let mut dup = caps.clone();
    dup.entries.push(dup.entries[0].clone());
    assert!(b.act(&request, &dup, &grants, C, 1, &mut api).is_err());
    for name in [
        "shell.exec",
        "editor.shell",
        "unknown.act",
        "editor.read",
        "editor.publish",
    ] {
        assert!(
            b.act(&act(name), &caps, &grants, C, 1, &mut api).is_err(),
            "{name}"
        );
    }
    assert!(
        api.calls.is_empty(),
        "denied calls must not reach the adapter"
    );
    assert!(
        b.open(
            "receipt",
            &read("receipt.read"),
            &caps,
            &grants,
            C,
            1,
            &mut api
        )
        .is_err()
    );
    assert!(
        b.open("editor", &read("editor.read"), &caps, &deny, C, 1, &mut api)
            .is_err()
    );
    let mut exclusive = caps.clone();
    exclusive.entries[0].exclusive.push("editor.lock".into());
    assert!(
        b.act(&request, &exclusive, &grants, C, 1, &mut api)
            .is_err()
    );
    let mut owner = grants.clone();
    owner.entries[0].resources.push("editor.lock".into());
    let mut duplicate_owner = owner.clone();
    duplicate_owner.entries.push(owner.entries[0].clone());
    assert!(
        b.act(&request, &exclusive, &duplicate_owner, C, 1, &mut api)
            .is_err()
    );
    assert!(api.calls.is_empty());
    b.act(&request, &exclusive, &owner, C, 1, &mut api).unwrap();
    assert_eq!(api.calls, vec![request.to_cbor().unwrap()]);
    // A view is not authority: revoke between render and act.
    b.open(
        "editor",
        &read("editor.read"),
        &caps,
        &grants,
        C,
        1,
        &mut api,
    )
    .unwrap();
    let count = api.calls.len();
    assert!(
        b.act(&act("editor.publish"), &caps, &deny, C, 1, &mut api)
            .is_err()
    );
    assert_eq!(api.calls.len(), count);
}

#[test]
fn sfmd_pins_bounds_and_failed_outcomes() {
    let views = catalog(1);
    let mut changed = views.clone();
    changed[0].operations[0].requires.clear();
    assert!(Bridge::new(changed, &schema_pin(&Bridge::document(&views).unwrap())).is_err());
    let mut bad = views.clone();
    bad[0].operations[0].name = "shell.exec".into();
    assert!(Bridge::document(&bad).is_err());
    let mut bad = views.clone();
    bad[0].operations[0].schema = vec![0; MAX_VIEW_BYTES + 1];
    assert!(Bridge::document(&bad).is_err());
    let mut b = bridge(&views);
    let caps = caps(&views);
    let grants = grants(&caps);
    let mut api = LocalAdapter {
        fail: true,
        ..Default::default()
    };
    assert!(
        b.act(&act("editor.prepare"), &caps, &grants, C, 1, &mut api)
            .is_err()
    );
    assert!(
        b.act(&act("editor.publish"), &caps, &grants, C, 1, &mut api)
            .is_err()
    );
    let (text, _) = b
        .open(
            "editor",
            &read("editor.read"),
            &caps,
            &grants,
            C,
            1,
            &mut api,
        )
        .unwrap();
    assert!(!text.contains("editor.publish"));
    assert!(text.len() <= MAX_VIEW_BYTES);
    assert_eq!(estimated_tokens("abcde"), 2);
}

// Each prerequisite is a valid 80-byte atom (88 encoded bytes).
fn large_requirements(count: usize) -> std::collections::BTreeSet<String> {
    (0..count).map(|n| format!("f{n:079}")).collect()
}

#[test]
fn oversized_view_prerequisites_rejected() {
    let mut views = catalog(0);
    views[0].requires = large_requirements(2000);
    // Sorted last: reaching this invalid atom would mean encoding continued
    // beyond the budget. This distinguishes early refusal from a late check.
    views[0].requires.insert("~invalid".into());
    assert_eq!(Bridge::document(&views).unwrap_err(), "catalog byte budget");
}

#[test]
fn oversized_operation_prerequisites_rejected() {
    let mut views = catalog(0);
    views[0].operations[0].requires = large_requirements(2000);
    views[0].operations[0].requires.insert("~invalid".into());
    assert_eq!(Bridge::document(&views).unwrap_err(), "catalog byte budget");
}

#[test]
fn exact_catalog_budget_and_pin_stable() {
    let mut facts = large_requirements(744);
    facts.insert("z".repeat(14));
    let mut views = vec![View {
        name: "v".into(),
        requires: facts,
        operations: vec![],
    }];
    // Independent canonical fixture: magic, view field, fact count, sorted
    // length-prefixed facts, operation count. No implementation-derived padding.
    let mut expected = b"sfmd-prototype-v1".to_vec();
    expected.extend_from_slice(&1_u64.to_be_bytes());
    expected.push(b'v');
    expected.extend_from_slice(&745_u64.to_be_bytes());
    for fact in &views[0].requires {
        expected.extend_from_slice(&(fact.len() as u64).to_be_bytes());
        expected.extend_from_slice(fact.as_bytes());
    }
    expected.extend_from_slice(&0_u64.to_be_bytes());
    assert_eq!(expected.len(), MAX_CATALOG_BYTES);
    let bytes = Bridge::document(&views).unwrap();
    assert_eq!(bytes, expected);
    let pin = "sha256:39218a9a1d30ea8069d1e81513109884ca09b262eaed1bdd5ea14e3454d713dc";
    assert_eq!(schema_pin(&expected), pin);
    assert_eq!(Bridge::new(views.clone(), pin).unwrap().document_pin(), pin);
    // A single extra payload byte is enough to refuse the whole catalog.
    views[0].requires.remove(&"z".repeat(14));
    views[0].requires.insert("z".repeat(15));
    assert_eq!(Bridge::document(&views).unwrap_err(), "catalog byte budget");
    assert!(Bridge::new(views, &pin).is_err());
}

#[test]
fn multi_view_cumulative_budget() {
    let views: Vec<_> = (0..2)
        .map(|n| View {
            name: format!("v{n}"),
            requires: large_requirements(400),
            operations: vec![],
        })
        .collect();
    for view in &views {
        assert!(Bridge::document(std::slice::from_ref(view)).unwrap().len() < MAX_CATALOG_BYTES);
    }
    assert_eq!(Bridge::document(&views).unwrap_err(), "catalog byte budget");
}

struct Script {
    fixture: Value,
    tape: Tape,
}
impl Engine for Script {
    fn execute(
        &mut self,
        inputs: &Value,
        host: &mut StepHost,
    ) -> coglet_runtime::Result<EngineReport> {
        let (_, recording) = episode_with(true, 24, &mut self.tape);
        let mut script = self.fixture.clone();
        script["writes"] = json!({"/data/sfmd-recording":hex::encode(recording)});
        MockEngine::new(script).execute(inputs, host)
    }
}

#[test]
fn sfmd_recorded_trace_replays_bit_for_bit() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let fixture = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "manage-step")
        .unwrap()["steps"][0]["send"]
        .clone();
    let mut runtime = Runtime::from_fixture(&fixture).unwrap();
    let mut replay = runtime.clone();
    let mut program = Script {
        fixture: fixture["guest_script"].clone(),
        tape: Tape::default(),
    };
    let result = runtime.step(&fixture["inputs"], &mut program).unwrap();
    let mut tape = program.tape.clone();
    tape.cursor = Some(0);
    let expected = vec![result["state_hash"].as_str().unwrap().to_owned()];
    let mut offline = Script {
        fixture: fixture["guest_script"].clone(),
        tape: tape.clone(),
    };
    assert_eq!(
        replay.replay(runtime.records(), &mut offline).unwrap(),
        expected
    );
    assert_eq!(offline.tape.cursor, Some(offline.tape.entries.len()));
    // Re-execution must consume exact recorded Read/Act requests and outcomes.
    // Mutating a recorded snapshot changes the journal/tree and fails replay.
    tape.entries[0].1[0] ^= 1;
    let mut replay = Runtime::from_fixture(&fixture).unwrap();
    assert!(
        replay
            .replay(
                runtime.records(),
                &mut Script {
                    fixture: fixture["guest_script"].clone(),
                    tape
                }
            )
            .is_err()
    );
}
