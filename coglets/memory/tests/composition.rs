use coglet_guest_rust::{Context, Event, Host, HostError, Operation};
use coglet_memory_guest::coworld::{Memory, Write, composition::*, guest};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Clone, Default)]
struct Overlay {
    files: BTreeMap<String, Vec<u8>>,
    fail: bool,
}
impl Host for Overlay {
    fn call(&mut self, _: Operation, _: &[u8]) -> i32 {
        panic!("no effects")
    }
    fn read_file(&mut self, p: &str) -> Result<Option<Vec<u8>>, HostError> {
        assert!(
            [guest::CONFIG, guest::STATE].contains(&p),
            "inbox must use bounded reads"
        );
        Ok(self.files.get(p).cloned())
    }
    fn read_file_range(
        &mut self,
        p: &str,
        offset: u64,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, HostError> {
        assert_eq!(p, "/data/inbox.jsonl");
        assert!(limit <= 65537 || (offset == 0 && limit == 1024 * 1024 + 1));
        Ok(self.files.get(p).map(|bytes| {
            let start = usize::try_from(offset).unwrap().min(bytes.len());
            bytes[start..bytes.len().min(start + limit)].to_vec()
        }))
    }
    fn write_file(&mut self, p: &str, b: &[u8]) -> Result<(), HostError> {
        assert_eq!(p, guest::STATE);
        if self.fail {
            return Err(HostError::ResourceExhausted);
        }
        self.files.insert(p.into(), b.to_vec());
        Ok(())
    }
}
fn command(h: &mut Overlay, n: u64, payload: Value) -> Event {
    let source = format!("coglet:{}", "a".repeat(64));
    let id = format!("{n:032x}");
    let event = json!({"source":source,"seq":n,"logical_time":n,"kind":"memory.command","payload":payload,"correlation_id":id});
    let row = json!({"index":n,"id":id,"sender":source,"event":event});
    let bytes = h.files.entry("/data/inbox.jsonl".into()).or_default();
    bytes.extend(serde_json::to_vec(&row).unwrap());
    bytes.push(b'\n');
    serde_json::from_value(json!({"source":source,"seq":n,"logical_time":n,"kind":"runtime.inbox","payload":{"index":n,"id":id},"correlation_id":id})).unwrap()
}
fn run(h: &mut Overlay, events: &[Event]) -> Result<(), HostError> {
    let mut staged = h.clone();
    guest::wake(&mut Context::new(&mut staged, 0, 0, 0), events)?;
    *h = staged;
    Ok(())
}

fn state(h: &Overlay) -> Value {
    serde_json::from_slice(&h.files[guest::STATE]).unwrap()
}
fn send(h: &mut Overlay, payload: Value) -> Value {
    let n = h
        .files
        .get(guest::STATE)
        .map(|_| state(h)["next_index"].as_u64().unwrap())
        .unwrap_or(0);
    let e = command(h, n, payload);
    run(h, &[e]).unwrap();
    state(h)["replies"][0].clone()
}
fn write(h: &mut Overlay, write: Value) -> Value {
    let rev = h
        .files
        .get(guest::STATE)
        .map(|_| state(h)["memory"]["revision"].as_u64().unwrap())
        .unwrap_or(0);
    send(
        h,
        json!({"method":"memory.write","coworld":"arena","expected_revision":rev,"write":write}),
    )
}
fn scope() -> Value {
    json!({"adapter_kinds":["minecraft"],"required_capabilities":["mc.place"],"domain_tags":["building"],"negative_exclusions":["underwater"]})
}
fn context() -> Value {
    json!({"adapter_kind":"minecraft","capabilities":["mc.place"],"domain_tags":["building"],"preconditions":["stocked"]})
}
fn bundle() -> Value {
    json!({"id":"house","members":["walls","roof"],"preconditions":["stocked"],"postconditions":["sheltered"],"scope_profile":scope()})
}
fn query(h: &mut Overlay, context: Value) -> Value {
    send(
        h,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"bundle","id":"house","context":context}}),
    )
}
fn setup() -> Overlay {
    let mut h = Overlay::default();
    h.files
        .insert(guest::CONFIG.into(), br#"{"coworld":"arena"}"#.to_vec());
    for id in ["roof", "walls"] {
        let skill = json!({"id":id,"scope":{"kind":"general"},"description":"house building","parameters":{"properties":{},"required":[]},"requires":["mc.place"],"evidence":[],"managed_code_sha256":null,"data":{"kind":"palette","blocks":["stone"]}});
        assert!(
            write(&mut h, json!({"kind":"skill","skill":skill}))
                .get("error")
                .is_none()
        );
    }
    h
}
#[test]
fn composition_guest_persists_reopens_same_ordered_bundle() {
    let mut h = setup();
    assert!(
        write(&mut h, json!({"kind":"bundle","bundle":bundle()}))
            .get("error")
            .is_none()
    );
    let result = query(&mut h, context());
    assert_eq!(result["value"]["bundle"], bundle());
    assert_eq!(result["value"]["skills"][0]["id"], "walls");
    assert_eq!(result["value"]["skills"][1]["id"], "roof");
    let memory: Memory = serde_json::from_value(state(&h)["memory"].clone()).unwrap();
    let bytes = memory.encode().unwrap();
    assert_eq!(
        Memory::decode(&bytes, "arena").unwrap().encode().unwrap(),
        bytes
    );
    let mut reopened = Overlay {
        files: h.files,
        fail: false,
    };
    assert_eq!(query(&mut reopened, context())["value"], result["value"]);
}
#[test]
fn composition_refuses_context_mismatches_and_set_aside_without_partial_results() {
    let mut h = setup();
    write(&mut h, json!({"kind":"bundle","bundle":bundle()}));
    for (key, value) in [
        ("adapter_kind", json!("browser")),
        ("capabilities", json!([])),
        ("domain_tags", json!([])),
        ("domain_tags", json!(["building", "underwater"])),
        ("preconditions", json!([])),
    ] {
        let mut c = context();
        c[key] = value;
        assert_eq!(query(&mut h, c)["error"], "command_refused");
    }
    assert!(query(&mut h, context()).get("error").is_none());
    write(
        &mut h,
        json!({"kind":"set_aside","entry":{"skill_id":"roof","version":1,"reason":"surprise","set_aside_at":1,"rollback_version":null}}),
    );
    let reply = query(&mut h, context());
    assert_eq!(reply["error"], "command_refused");
    assert!(reply.get("value").is_none());
}
#[test]
fn composition_member_profiles_and_current_capabilities_filter_every_member() {
    let mut h = setup();
    let mut b = bundle();
    b["scope_profile"] = json!(ScopeProfile::default());
    write(&mut h, json!({"kind":"bundle","bundle":b}));
    let mut c = context();
    c["capabilities"] = json!([]);
    assert_eq!(query(&mut h, c)["error"], "command_refused");
    for (key, value) in [
        ("adapter_kinds", json!(["browser"])),
        ("domain_tags", json!(["ocean"])),
        ("negative_exclusions", json!(["building"])),
        ("required_capabilities", json!(["mc.fly"])),
    ] {
        let mut p = scope();
        p[key] = value;
        assert!(
            write(
                &mut h,
                json!({"kind":"skill_profile","profile":{"skill_id":"roof","scope_profile":p}})
            )
            .get("error")
            .is_none()
        );
        assert_eq!(query(&mut h, context())["error"], "command_refused");
    }
    write(
        &mut h,
        json!({"kind":"skill_profile","profile":{"skill_id":"roof","scope_profile":scope()}}),
    );
    assert!(query(&mut h, context()).get("error").is_none());
    // Old singles query retains its preexisting capability-only semantics.
    let reply = send(
        &mut h,
        json!({"method":"memory.query","coworld":"arena","query":{"kind":"skills","intent":"house","capabilities":["mc.place"],"k":2}}),
    );
    assert_eq!(reply["value"].as_array().unwrap().len(), 2);
}
#[test]
fn composition_aggregate_reply_bound_checks_admission_and_member_replacement() {
    fn large_skill(h: &Overlay, id: &str) -> Value {
        let mut skill = state(h)["memory"]["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap()
            .clone();
        // Valid individual skill, but two such members cannot fit one reply.
        skill["data"] = json!({"kind":"blueprint","palette":["stone"],"voxels":
            (0..700).map(|x| json!({"at":{"x":x,"y":64,"z":0},"palette_index":0})).collect::<Vec<_>>()});
        skill
    }
    let mut h = setup();
    let roof = large_skill(&h, "roof");
    let walls = large_skill(&h, "walls");
    assert!(
        write(&mut h, json!({"kind":"skill","skill":roof}))
            .get("error")
            .is_none()
    );
    assert!(
        write(&mut h, json!({"kind":"bundle","bundle":bundle()}))
            .get("error")
            .is_none()
    );
    assert!(query(&mut h, context()).get("value").is_some());
    let before = state(&h)["memory"].clone();
    assert_eq!(
        write(&mut h, json!({"kind":"skill","skill":walls}))["error"],
        "command_refused"
    );
    assert_eq!(state(&h)["memory"], before);
    assert!(query(&mut h, context()).get("value").is_some());

    let mut h = setup();
    write(&mut h, json!({"kind":"skill","skill":roof}));
    write(&mut h, json!({"kind":"skill","skill":walls}));
    let before = state(&h)["memory"].clone();
    assert_eq!(
        write(&mut h, json!({"kind":"bundle","bundle":bundle()}))["error"],
        "command_refused"
    );
    assert_eq!(state(&h)["memory"], before);
}
#[test]
fn composition_invalid_writes_are_atomic_and_old_snapshots_roundtrip() {
    let mut h = setup();
    for members in [
        json!([]),
        json!(["walls", "missing"]),
        json!(["walls", "walls"]),
        json!(vec!["walls"; 9]),
    ] {
        let before = state(&h)["memory"].clone();
        let mut b = bundle();
        b["members"] = members;
        assert_eq!(
            write(&mut h, json!({"kind":"bundle","bundle":b}))["error"],
            "command_refused"
        );
        assert_eq!(state(&h)["memory"], before);
        let mut m: Memory = serde_json::from_value(before).unwrap();
        let bytes = m.encode().unwrap();
        let w: Write = serde_json::from_value(json!({"kind":"bundle","bundle":b})).unwrap();
        assert!(m.write("arena", m.revision(), w).is_err());
        assert_eq!(m.encode().unwrap(), bytes);
    }
    let mut m: Memory = serde_json::from_value(state(&h)["memory"].clone()).unwrap();
    let bytes = m.encode().unwrap();
    let b: Bundle = serde_json::from_value(bundle()).unwrap();
    assert!(m.write("arena", 0, Write::Bundle { bundle: b }).is_err());
    assert_eq!(m.encode().unwrap(), bytes);
    let old = Memory::new("arena".into()).unwrap().encode().unwrap();
    assert!(!String::from_utf8_lossy(&old).contains("bundles"));
    assert!(!String::from_utf8_lossy(&old).contains("skill_profiles"));
    assert_eq!(
        Memory::decode(&old, "arena").unwrap().encode().unwrap(),
        old
    );
}
